import logging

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
        win32gui.SendMessageTimeout(progman, 0x052C, 0xD, 0x1, win32con.SMTO_NORMAL, 1000)
        win32gui.SendMessageTimeout(progman, 0x052C, 0, 0, win32con.SMTO_NORMAL, 1000)
    except Exception as e:
        log.warning("Progman ne répond pas : %s", e)

    defview = win32gui.FindWindowEx(progman, 0, "SHELLDLL_DefView", None)
    child_worker = win32gui.FindWindowEx(progman, 0, "WorkerW", None)
    if defview and child_worker:
        return progman, defview

    found = []

    def enum(hwnd, _):
        if win32gui.FindWindowEx(hwnd, 0, "SHELLDLL_DefView", None):
            w = win32gui.FindWindowEx(0, hwnd, "WorkerW", None)
            if w:
                found.append(w)
        return True

    win32gui.EnumWindows(enum, None)
    return (found[0], None) if found else None


def _ensure_layered(hwnd):
    ex = win32gui.GetWindowLong(hwnd, win32con.GWL_EXSTYLE)
    if not ex & win32con.WS_EX_LAYERED:
        win32gui.SetWindowLong(hwnd, win32con.GWL_EXSTYLE, ex | win32con.WS_EX_LAYERED)
        win32gui.SetLayeredWindowAttributes(hwnd, 0, 255, win32con.LWA_ALPHA)
        return True
    return False


def keep_embedded(hwnd, host):
    """24H2+: our window must stay layered and sit between the icons (SHELLDLL_DefView) and the
    wallpaper (WorkerW), otherwise Windows draws the normal wallpaper over it. Returns True if fixed."""
    if not host or not host[1]:
        return False
    progman, defview = host
    fixed = _ensure_layered(hwnd)
    order = []
    c = win32gui.GetWindow(progman, win32con.GW_CHILD)
    while c:
        order.append(c)
        c = win32gui.GetWindow(c, win32con.GW_HWNDNEXT)
    workers = [w for w in order if win32gui.GetClassName(w) == "WorkerW"]
    if hwnd not in order:
        return fixed
    flags = win32con.SWP_NOMOVE | win32con.SWP_NOSIZE | win32con.SWP_NOACTIVATE
    if defview in order and order.index(hwnd) < order.index(defview):
        win32gui.SetWindowPos(hwnd, defview, 0, 0, 0, 0, flags)  # under the icons
        fixed = True
    for w in workers:  # the wallpaper goes below us
        if order.index(w) < order.index(hwnd):
            win32gui.SetWindowPos(w, hwnd, 0, 0, 0, 0, flags)
            fixed = True
    return fixed


def embed_window(hwnd, rect, host=None):
    """Puts hwnd behind the desktop icons at the screen rect. Returns the host (parent, insert_after) or None."""
    host = host or find_wallpaper_host()
    if not host:
        return None
    parent, insert_after = host
    if insert_after:  # 24H2+: Progman composes its children, the window must be layered
        _ensure_layered(hwnd)
    style = win32gui.GetWindowLong(hwnd, win32con.GWL_STYLE)
    win32gui.SetWindowLong(hwnd, win32con.GWL_STYLE, (style & ~win32con.WS_POPUP) | win32con.WS_CHILD)
    win32gui.SetParent(hwnd, parent)
    # Child coordinates are relative to the host, which starts at the virtual-screen origin.
    vx = win32api.GetSystemMetrics(win32con.SM_XVIRTUALSCREEN)
    vy = win32api.GetSystemMetrics(win32con.SM_YVIRTUALSCREEN)
    win32gui.SetWindowPos(hwnd, insert_after or 0, rect.x() - vx, rect.y() - vy, rect.width(), rect.height(),
                          win32con.SWP_NOACTIVATE | win32con.SWP_SHOWWINDOW |
                          (0 if insert_after else win32con.SWP_NOZORDER))
    keep_embedded(hwnd, host)
    log.info("Fond animé placé derrière les icônes du bureau (%s)", "24H2+" if insert_after else "classique")
    return host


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
