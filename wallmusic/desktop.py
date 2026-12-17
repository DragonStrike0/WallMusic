import logging
import time

import win32api
import win32con
import win32gui

log = logging.getLogger("wallmusic")


def find_wallpaper_host():
    """
    Returns (parent_hwnd, insert_after_hwnd) to put a window behind the desktop icons, or None.
    Classic Windows 10/11: a WorkerW is created behind the icons when Progman gets message 0x052C.
    Windows 11 24H2+: the WorkerW is a child of Progman; the window goes into Progman, under SHELLDLL_DefView.
    """
    progman = win32gui.FindWindow("Progman", None)
    if not progman:
        return None
    try:
        # A single (0xD, 1): Explorer reference-counts this message, a following (0, 0) RELEASES the
        # wallpaper layer it just created (that is what hid our window behind the normal wallpaper).
        win32gui.SendMessageTimeout(progman, 0x052C, 0xD, 0x1, win32con.SMTO_NORMAL, 1000)
    except Exception as e:
        log.warning("Progman ne répond pas : %s", e)

    for _ in range(10):  # the layer appears asynchronously
        defview = win32gui.FindWindowEx(progman, 0, "SHELLDLL_DefView", None)
        child_worker = win32gui.FindWindowEx(progman, 0, "WorkerW", None)
        if defview and child_worker:
            return progman, defview  # Windows 11 24H2+ ("raised desktop")
        if _classic_workerw():
            break
        time.sleep(0.1)

    w = _classic_workerw()
    return (w, None) if w else None


def _classic_workerw():
    """Classic layout: the WorkerW right after the top-level window that holds SHELLDLL_DefView."""
    found = []

    def enum(hwnd, _):
        if win32gui.FindWindowEx(hwnd, 0, "SHELLDLL_DefView", None):
            w = win32gui.FindWindowEx(0, hwnd, "WorkerW", None)
            if w:
                found.append(w)
        return True

    win32gui.EnumWindows(enum, None)
    return found[0] if found else None


_HOLDER_CLASS = "WallMusicHolder"
_holder_registered = False
_NOZ = win32con.SWP_NOMOVE | win32con.SWP_NOSIZE | win32con.SWP_NOACTIVATE


def _holder_wndproc(hwnd, msg, wp, lp):
    return win32gui.DefWindowProc(hwnd, msg, wp, lp)


def _register_holder():
    global _holder_registered
    if _holder_registered:
        return
    wc = win32gui.WNDCLASS()
    wc.lpszClassName = _HOLDER_CLASS
    wc.lpfnWndProc = _holder_wndproc
    wc.hInstance = win32api.GetModuleHandle(None)
    wc.hbrBackground = win32gui.GetStockObject(win32con.BLACK_BRUSH)
    win32gui.RegisterClass(wc)
    _holder_registered = True


def _children(parent):
    out = []
    c = win32gui.GetWindow(parent, win32con.GW_CHILD)
    while c:
        out.append(c)
        c = win32gui.GetWindow(c, win32con.GW_HWNDNEXT)
    return out


def keep_embedded(hwnd, host):
    """Raised desktop (24H2+): the holder must stay between the icons (SHELLDLL_DefView) and the wallpaper
    (WorkerW); Explorer may recreate or raise its WorkerW. Returns True if something was fixed."""
    if not host or len(host) < 3 or not host[2]:
        return False
    progman, defview, holder = host
    order = _children(progman)
    if holder not in order:
        return False
    fixed = False
    if defview in order and order.index(holder) < order.index(defview):
        win32gui.SetWindowPos(holder, defview, 0, 0, 0, 0, _NOZ)
        fixed = True
    for w in order:
        if win32gui.GetClassName(w) == "WorkerW" and order.index(w) < order.index(holder):
            win32gui.SetWindowPos(w, win32con.HWND_BOTTOM, 0, 0, 0, 0, _NOZ)
            fixed = True
    return fixed


def embed_window(hwnd, rect, host=None):
    """Puts hwnd behind the desktop icons at the screen rect.
    Returns the host (parent, insert_after, holder) or None.
    Raised desktop (Windows 11 24H2+): Progman only composes LAYERED children created as children, so we
    create a layered holder inside Progman and put our (plain) window inside it. Converting an existing
    window to a layered child is not drawn on recent builds (tested on 26300).
    Classic desktop: our window becomes a child of the WorkerW behind the icons."""
    host = host or find_wallpaper_host()
    if not host:
        return None
    parent, insert_after = host
    vx = win32api.GetSystemMetrics(win32con.SM_XVIRTUALSCREEN)
    vy = win32api.GetSystemMetrics(win32con.SM_YVIRTUALSCREEN)
    x, y, w, h = rect.x() - vx, rect.y() - vy, rect.width(), rect.height()

    style = win32gui.GetWindowLong(hwnd, win32con.GWL_STYLE)
    win32gui.SetWindowLong(hwnd, win32con.GWL_STYLE, (style & ~win32con.WS_POPUP) | win32con.WS_CHILD)

    if insert_after:
        _register_holder()
        holder = win32gui.CreateWindowEx(
            win32con.WS_EX_LAYERED | win32con.WS_EX_TOOLWINDOW | win32con.WS_EX_NOACTIVATE,
            _HOLDER_CLASS, "WallMusic", win32con.WS_CHILD | win32con.WS_CLIPSIBLINGS | win32con.WS_CLIPCHILDREN,
            x, y, w, h, parent, 0, win32api.GetModuleHandle(None), None)
        win32gui.SetLayeredWindowAttributes(holder, 0, 255, win32con.LWA_ALPHA)
        win32gui.SetParent(hwnd, holder)
        win32gui.SetWindowPos(hwnd, 0, 0, 0, w, h, win32con.SWP_NOZORDER | win32con.SWP_NOACTIVATE |
                              win32con.SWP_SHOWWINDOW)
        win32gui.SetWindowPos(holder, insert_after, 0, 0, 0, 0, _NOZ)
        win32gui.ShowWindow(holder, win32con.SW_SHOWNA)
        host = (parent, insert_after, holder)
        keep_embedded(hwnd, host)
        log.info("Fond animé placé derrière les icônes du bureau (24H2+)")
        return host

    win32gui.SetParent(hwnd, parent)
    win32gui.SetWindowPos(hwnd, 0, x, y, w, h, win32con.SWP_NOACTIVATE | win32con.SWP_SHOWWINDOW |
                          win32con.SWP_NOZORDER)
    log.info("Fond animé placé derrière les icônes du bureau (classique)")
    return (parent, None, None)


def release(host):
    """Destroy our holder (the Qt window inside goes with it)."""
    try:
        if host and len(host) > 2 and host[2] and win32gui.IsWindow(host[2]):
            win32gui.DestroyWindow(host[2])
    except Exception:
        pass


def host_alive(host):
    return bool(host) and bool(win32gui.IsWindow(host[0]))


def desktop_ready():
    """Explorer is running again (after a restart) with its icons view."""
    progman = win32gui.FindWindow("Progman", None)
    return bool(progman) and bool(win32gui.FindWindowEx(progman, 0, "SHELLDLL_DefView", None) or
                                  _defview_in_workerw())


def _defview_in_workerw():
    found = []

    def enum(hwnd, _):
        if win32gui.FindWindowEx(hwnd, 0, "SHELLDLL_DefView", None):
            found.append(hwnd)
        return True

    win32gui.EnumWindows(enum, None)
    return bool(found)


def push_to_bottom(hwnd):
    try:
        win32gui.SetWindowPos(hwnd, win32con.HWND_BOTTOM, 0, 0, 0, 0,
                              win32con.SWP_NOMOVE | win32con.SWP_NOSIZE | win32con.SWP_NOACTIVATE)
    except Exception:
        pass


def refresh_desktop_wallpaper():
    """Make Explorer redraw the normal wallpaper (removes the last frame after quitting)."""
    try:
        path = win32gui.SystemParametersInfo(win32con.SPI_GETDESKWALLPAPER)
        win32gui.SystemParametersInfo(win32con.SPI_SETDESKWALLPAPER, path, 0)
    except Exception as e:
        log.debug("Rafraîchissement du fond impossible : %s", e)


def foreground_covers(screen_rect, own_hwnds=()):
    """True when the foreground window is fullscreen or maximized on this screen (wallpaper hidden)."""
    try:
        fg = win32gui.GetForegroundWindow()
        if not fg or fg in own_hwnds or win32gui.GetClassName(fg) in ("Progman", "WorkerW", "Shell_TrayWnd"):
            return False
        l, t, r, b = win32gui.GetWindowRect(fg)
        if not screen_rect.contains((l + r) // 2, (t + b) // 2):
            return False
        if win32gui.IsZoomed(fg):
            return True
        return (l <= screen_rect.left() and t <= screen_rect.top()
                and r >= screen_rect.right() + 1 and b >= screen_rect.bottom() + 1)
    except Exception:
        return False
