//! Embeds the Windows resources (application icon + manifest) without needing rc.exe or windres:
//! writes a COFF object holding a `.rsrc` section and passes it to the linker.
use std::path::PathBuf;

const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" xmlns:asmv3="urn:schemas-microsoft-com:asm.v3" manifestVersion="1.0">
  <assemblyIdentity name="WallMusic" type="win32" version="3.0.0.0"/>
  <dependency><dependentAssembly>
    <assemblyIdentity language="*" name="Microsoft.Windows.Common-Controls" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" type="win32" version="6.0.0.0"/>
  </dependentAssembly></dependency>
  <!-- supportedOS up to Windows 10/11: needed for layered child windows (wallpaper on the 24H2+ desktop) -->
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1"><application>
    <supportedOS Id="{35138b9a-5d96-4fbd-8e2d-a2440225f93a}"/>
    <supportedOS Id="{4a2f28e3-53b9-4441-ba9c-d69d4a4a6e38}"/>
    <supportedOS Id="{1f676c76-80e1-4239-95bb-83d0f6d0da78}"/>
    <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
  </application></compatibility>
  <asmv3:application><asmv3:windowsSettings>
    <activeCodePage xmlns="http://schemas.microsoft.com/SMI/2019/WindowsSettings">UTF-8</activeCodePage>
    <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
    <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">permonitorv2,permonitor</dpiAwareness>
    <heapType xmlns="http://schemas.microsoft.com/SMI/2020/WindowsSettings">SegmentHeap</heapType>
    <longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>
  </asmv3:windowsSettings></asmv3:application>
  <asmv3:trustInfo><asmv3:security><asmv3:requestedPrivileges>
    <asmv3:requestedExecutionLevel level="asInvoker" uiAccess="false"/>
  </asmv3:requestedPrivileges></asmv3:security></asmv3:trustInfo>
</assembly>
"#;

const RT_ICON: u32 = 3;
const RT_GROUP_ICON: u32 = 14;
const RT_MANIFEST: u32 = 24;
const LANG: u32 = 0x0409;

fn u16le(v: &[u8], at: usize) -> u16 { u16::from_le_bytes([v[at], v[at + 1]]) }
fn u32le(v: &[u8], at: usize) -> u32 { u32::from_le_bytes([v[at], v[at + 1], v[at + 2], v[at + 3]]) }

/// .ico file -> (RT_ICON images, RT_GROUP_ICON directory). Image i gets resource id i + 1.
fn split_ico(ico: &[u8]) -> (Vec<Vec<u8>>, Vec<u8>) {
    assert!(u16le(ico, 2) == 1, "not an .ico file");
    let n = u16le(ico, 4) as usize;
    let mut images = Vec::new();
    let mut group = vec![0, 0, 1, 0];
    group.extend_from_slice(&(n as u16).to_le_bytes());
    for i in 0..n {
        let e = 6 + i * 16;
        let (size, offset) = (u32le(ico, e + 8) as usize, u32le(ico, e + 12) as usize);
        images.push(ico[offset..offset + size].to_vec());
        group.extend_from_slice(&ico[e..e + 12]); // width, height, colors, reserved, planes, bit count, size
        group.extend_from_slice(&(i as u16 + 1).to_le_bytes());
    }
    (images, group)
}

/// COFF object (x86-64) with one `.rsrc` section: resource directory tree + data.
fn resource_object(resources: &[(u32, u32, Vec<u8>)]) -> Vec<u8> {
    let mut types: Vec<u32> = resources.iter().map(|r| r.0).collect();
    types.dedup();
    let dir_size = |entries: usize| 16 + 8 * entries;
    let ids_of = |t: u32| resources.iter().enumerate().filter(move |(_, r)| r.0 == t);

    // Layout: root dir, one dir per type, one language dir per resource, data entries, data.
    let mut off = dir_size(types.len());
    let mut type_dir = Vec::new();
    for &t in &types { type_dir.push(off); off += dir_size(ids_of(t).count()); }
    let mut lang_dir = vec![0; resources.len()];
    for (i, _) in resources.iter().enumerate() { lang_dir[i] = off; off += dir_size(1); }
    let mut data_entry = vec![0; resources.len()];
    for (i, _) in resources.iter().enumerate() { data_entry[i] = off; off += 16; }
    let mut data_at = vec![0; resources.len()];
    for (i, r) in resources.iter().enumerate() { off = (off + 7) & !7; data_at[i] = off; off += r.2.len(); }
    let size = (off + 7) & !7;

    let mut sec = vec![0u8; size];
    let put32 = |s: &mut Vec<u8>, at: usize, v: u32| s[at..at + 4].copy_from_slice(&v.to_le_bytes());
    let dir_header = |s: &mut Vec<u8>, at: usize, n: usize| s[at + 14..at + 16].copy_from_slice(&(n as u16).to_le_bytes());

    dir_header(&mut sec, 0, types.len());
    for (k, &t) in types.iter().enumerate() {
        put32(&mut sec, 16 + 8 * k, t);
        put32(&mut sec, 16 + 8 * k + 4, 0x8000_0000 | type_dir[k] as u32);
        let ids: Vec<_> = ids_of(t).collect();
        dir_header(&mut sec, type_dir[k], ids.len());
        for (j, (i, r)) in ids.iter().enumerate() {
            put32(&mut sec, type_dir[k] + 16 + 8 * j, r.1);
            put32(&mut sec, type_dir[k] + 16 + 8 * j + 4, 0x8000_0000 | lang_dir[*i] as u32);
        }
    }
    let mut relocs = Vec::new();
    for (i, r) in resources.iter().enumerate() {
        dir_header(&mut sec, lang_dir[i], 1);
        put32(&mut sec, lang_dir[i] + 16, LANG);
        put32(&mut sec, lang_dir[i] + 20, data_entry[i] as u32);
        put32(&mut sec, data_entry[i], data_at[i] as u32); // RVA, fixed up by the linker
        put32(&mut sec, data_entry[i] + 4, r.2.len() as u32);
        sec[data_at[i]..data_at[i] + r.2.len()].copy_from_slice(&r.2);
        relocs.push(data_entry[i] as u32);
    }

    let mut obj = Vec::new();
    let raw_ptr = 20 + 40;
    let reloc_ptr = raw_ptr + sec.len();
    let sym_ptr = reloc_ptr + relocs.len() * 10;
    // file header
    obj.extend_from_slice(&0x8664u16.to_le_bytes());
    obj.extend_from_slice(&1u16.to_le_bytes());
    obj.extend_from_slice(&0u32.to_le_bytes());
    obj.extend_from_slice(&(sym_ptr as u32).to_le_bytes());
    obj.extend_from_slice(&1u32.to_le_bytes());
    obj.extend_from_slice(&0u16.to_le_bytes());
    obj.extend_from_slice(&0u16.to_le_bytes());
    // section header
    obj.extend_from_slice(b".rsrc\0\0\0");
    obj.extend_from_slice(&0u32.to_le_bytes());
    obj.extend_from_slice(&0u32.to_le_bytes());
    obj.extend_from_slice(&(sec.len() as u32).to_le_bytes());
    obj.extend_from_slice(&(raw_ptr as u32).to_le_bytes());
    obj.extend_from_slice(&(reloc_ptr as u32).to_le_bytes());
    obj.extend_from_slice(&0u32.to_le_bytes());
    obj.extend_from_slice(&(relocs.len() as u16).to_le_bytes());
    obj.extend_from_slice(&0u16.to_le_bytes());
    obj.extend_from_slice(&0x4000_0040u32.to_le_bytes()); // initialized data, read
    obj.extend_from_slice(&sec);
    for r in relocs {
        obj.extend_from_slice(&r.to_le_bytes());
        obj.extend_from_slice(&0u32.to_le_bytes()); // symbol 0 (.rsrc)
        obj.extend_from_slice(&3u16.to_le_bytes()); // IMAGE_REL_AMD64_ADDR32NB
    }
    // symbol table: the section symbol, then an empty string table
    obj.extend_from_slice(b".rsrc\0\0\0");
    obj.extend_from_slice(&0u32.to_le_bytes());
    obj.extend_from_slice(&1i16.to_le_bytes());
    obj.extend_from_slice(&0u16.to_le_bytes());
    obj.push(3); // IMAGE_SYM_CLASS_STATIC
    obj.push(0);
    obj.extend_from_slice(&4u32.to_le_bytes());
    obj
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/wallmusic.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows")
        || std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() != Ok("x86_64") {
        return;
    }
    let ico = std::fs::read("assets/wallmusic.ico").expect("assets/wallmusic.ico");
    let (images, group) = split_ico(&ico);
    let mut res: Vec<(u32, u32, Vec<u8>)> = images.into_iter().enumerate().map(|(i, d)| (RT_ICON, i as u32 + 1, d)).collect();
    res.push((RT_GROUP_ICON, 1, group));
    res.push((RT_MANIFEST, 1, MANIFEST.as_bytes().to_vec()));
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("resources.o");
    std::fs::write(&out, resource_object(&res)).unwrap();
    println!("cargo:rustc-link-arg-bins={}", out.display());
}
