//! Embeds `assets/lumen.ico` and a `PerMonitorV2` Win32 application manifest into
//! `lumen-win.exe` as a `.res` resource without external `rc.exe` or extra build dependencies.

use std::env;
use std::fs;
use std::path::PathBuf;

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_MANIFEST: u16 = 24;
const RES_HEADER_SIZE: u32 = 32;
const RES_MEMORY_FLAGS: u16 = 0x1030;
const RES_LANG_EN_US: u16 = 0x0409;

const NULL_RES_HEADER: [u8; 32] = [
    0x00, 0x00, 0x00, 0x00, // DataSize = 0
    0x20, 0x00, 0x00, 0x00, // HeaderSize = 32
    0xFF, 0xFF, 0x00, 0x00, // Type = ordinal 0
    0xFF, 0xFF, 0x00, 0x00, // Name = ordinal 0
    0x00, 0x00, 0x00, 0x00, // DataVersion = 0
    0x00, 0x00, // MemoryFlags = 0
    0x00, 0x00, // LanguageId = 0
    0x00, 0x00, 0x00, 0x00, // Version = 0
    0x00, 0x00, 0x00, 0x00, // Characteristics = 0
];

#[cfg_attr(test, allow(dead_code))]
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/lumen.ico");

    let manifest_dir =
        PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    let ico_path = manifest_dir.join("assets").join("lumen.ico");
    let ico_bytes = fs::read(&ico_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", ico_path.display()));
    let pkg_version = env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".to_string());
    let manifest_xml = build_app_manifest(&pkg_version);
    let res_bytes = encode_ico_and_manifest_to_res(&ico_bytes, manifest_xml.as_bytes())
        .unwrap_or_else(|err| panic!("failed to encode {} as .res: {err}", ico_path.display()));

    let res_path = out_dir.join("lumen.res");
    fs::write(&res_path, &res_bytes)
        .unwrap_or_else(|err| panic!("failed to write {}: {err}", res_path.display()));

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rustc-link-arg-bin=lumen-win={}", res_path.display());
    }
}

fn format_manifest_version(pkg_version: &str) -> String {
    let base = pkg_version.split(['-', '+']).next().unwrap_or("0.0.0");
    let mut parts = base
        .split('.')
        .map(|part| part.parse::<u16>().unwrap_or(0))
        .take(3);
    let major = parts.next().unwrap_or(0);
    let minor = parts.next().unwrap_or(0);
    let patch = parts.next().unwrap_or(0);
    format!("{major}.{minor}.{patch}.0")
}

fn build_app_manifest(pkg_version: &str) -> String {
    let version = format_manifest_version(pkg_version);
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity type="win32" name="Surfire.Lumen" version="{version}" processorArchitecture="*"/>
  <description>Lumen Launcher</description>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}}"/>
      <supportedOS Id="{{1f676c76-80e1-4239-95bb-83d0f6d0da78}}"/>
    </application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2, PerMonitor</dpiAwareness>
    </windowsSettings>
  </application>
</assembly>
"#
    )
}

#[cfg_attr(not(test), allow(dead_code))]
fn encode_ico_to_res(ico: &[u8]) -> Result<Vec<u8>, String> {
    encode_ico_and_manifest_to_res(ico, &[])
}

fn encode_ico_and_manifest_to_res(ico: &[u8], manifest_xml: &[u8]) -> Result<Vec<u8>, String> {
    if ico.len() < 6 {
        return Err("ICO buffer shorter than 6-byte ICONDIR header".to_string());
    }
    let reserved = u16::from_le_bytes([ico[0], ico[1]]);
    let res_type = u16::from_le_bytes([ico[2], ico[3]]);
    let count = u16::from_le_bytes([ico[4], ico[5]]);
    if reserved != 0 || res_type != 1 || count == 0 {
        return Err(format!(
            "invalid ICONDIR header: reserved={reserved}, type={res_type}, count={count}"
        ));
    }

    let dir_end = 6usize
        .checked_add((count as usize) * 16)
        .ok_or_else(|| "ICO directory size overflow".to_string())?;
    if ico.len() < dir_end {
        return Err(format!(
            "ICO truncated: len {} < directory end {dir_end}",
            ico.len()
        ));
    }

    let mut res = Vec::with_capacity(ico.len() + 512);
    res.extend_from_slice(&NULL_RES_HEADER);

    let mut grp_icon_dir = Vec::with_capacity(6 + (count as usize) * 14);
    grp_icon_dir.extend_from_slice(&0u16.to_le_bytes());
    grp_icon_dir.extend_from_slice(&1u16.to_le_bytes());
    grp_icon_dir.extend_from_slice(&count.to_le_bytes());

    for idx in 0..(count as usize) {
        let entry = &ico[6 + idx * 16..6 + (idx + 1) * 16];
        let data_size = u32::from_le_bytes([entry[8], entry[9], entry[10], entry[11]]) as usize;
        let data_offset = u32::from_le_bytes([entry[12], entry[13], entry[14], entry[15]]) as usize;
        let data_end = data_offset
            .checked_add(data_size)
            .ok_or_else(|| format!("ICO frame {idx} offset overflow"))?;
        if data_size == 0 || data_end > ico.len() {
            return Err(format!(
                "ICO frame {idx} out of bounds: offset={data_offset}, size={data_size}, len={}",
                ico.len()
            ));
        }
        let icon_id = u16::try_from(idx + 1)
            .map_err(|_| format!("ICO frame index {idx} exceeds u16 resource ID"))?;
        let frame = &ico[data_offset..data_end];
        push_res_entry(&mut res, RT_ICON, icon_id, frame)?;

        // GRPICONDIRENTRY: first 12 bytes of ICONDIRENTRY + 2-byte resource ID.
        grp_icon_dir.extend_from_slice(&entry[..12]);
        grp_icon_dir.extend_from_slice(&icon_id.to_le_bytes());
    }

    push_res_entry(&mut res, RT_GROUP_ICON, 1, &grp_icon_dir)?;
    if !manifest_xml.is_empty() {
        push_res_entry(&mut res, RT_MANIFEST, 1, manifest_xml)?;
    }
    Ok(res)
}

fn push_res_entry(
    out: &mut Vec<u8>,
    type_id: u16,
    name_id: u16,
    data: &[u8],
) -> Result<(), String> {
    let data_size = u32::try_from(data.len())
        .map_err(|_| format!("resource ({type_id}, {name_id}) exceeds u32 size"))?;

    out.extend_from_slice(&data_size.to_le_bytes());
    out.extend_from_slice(&RES_HEADER_SIZE.to_le_bytes());
    out.extend_from_slice(&0xFFFFu16.to_le_bytes());
    out.extend_from_slice(&type_id.to_le_bytes());
    out.extend_from_slice(&0xFFFFu16.to_le_bytes());
    out.extend_from_slice(&name_id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // DataVersion
    out.extend_from_slice(&RES_MEMORY_FLAGS.to_le_bytes());
    out.extend_from_slice(&RES_LANG_EN_US.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // Version
    out.extend_from_slice(&0u32.to_le_bytes()); // Characteristics
    out.extend_from_slice(data);

    let pad = (4 - (data.len() % 4)) % 4;
    out.resize(out.len() + pad, 0);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_ico_into_aligned_win32_res_records() {
        let frame_a = vec![0x89, b'P', b'N', b'G', 0x0D]; // 5 bytes -> 3 bytes pad
        let frame_b = vec![0x89, b'P', b'N', b'G']; // 4 bytes -> 0 bytes pad
        let mut ico = Vec::new();
        ico.extend_from_slice(&0u16.to_le_bytes());
        ico.extend_from_slice(&1u16.to_le_bytes());
        ico.extend_from_slice(&2u16.to_le_bytes());

        let off_a = 6 + 32;
        let off_b = off_a + frame_a.len();
        ico.extend_from_slice(&[16, 16, 0, 0, 1, 0, 32, 0]);
        ico.extend_from_slice(&(frame_a.len() as u32).to_le_bytes());
        ico.extend_from_slice(&(off_a as u32).to_le_bytes());

        ico.extend_from_slice(&[0, 0, 0, 0, 1, 0, 32, 0]);
        ico.extend_from_slice(&(frame_b.len() as u32).to_le_bytes());
        ico.extend_from_slice(&(off_b as u32).to_le_bytes());

        ico.extend_from_slice(&frame_a);
        ico.extend_from_slice(&frame_b);

        let res = encode_ico_to_res(&ico).expect("encode .res");
        assert_eq!(&res[..32], &NULL_RES_HEADER);
        assert_eq!(res.len() % 4, 0);

        let mut cursor = 32usize;
        let mut records = Vec::new();
        while cursor < res.len() {
            assert_eq!(cursor % 4, 0);
            let data_size =
                u32::from_le_bytes(res[cursor..cursor + 4].try_into().unwrap()) as usize;
            let hdr_size =
                u32::from_le_bytes(res[cursor + 4..cursor + 8].try_into().unwrap()) as usize;
            assert_eq!(hdr_size, 32);
            let type_marker = u16::from_le_bytes(res[cursor + 8..cursor + 10].try_into().unwrap());
            let type_id = u16::from_le_bytes(res[cursor + 10..cursor + 12].try_into().unwrap());
            let name_marker = u16::from_le_bytes(res[cursor + 12..cursor + 14].try_into().unwrap());
            let name_id = u16::from_le_bytes(res[cursor + 14..cursor + 16].try_into().unwrap());
            let flags = u16::from_le_bytes(res[cursor + 20..cursor + 22].try_into().unwrap());
            let lang = u16::from_le_bytes(res[cursor + 22..cursor + 24].try_into().unwrap());
            assert_eq!(type_marker, 0xFFFF);
            assert_eq!(name_marker, 0xFFFF);
            assert_eq!(flags, RES_MEMORY_FLAGS);
            assert_eq!(lang, RES_LANG_EN_US);
            let payload = res[cursor + 32..cursor + 32 + data_size].to_vec();
            records.push((type_id, name_id, payload));
            let pad = (4 - (data_size % 4)) % 4;
            cursor += 32 + data_size + pad;
        }

        assert_eq!(records.len(), 3);
        assert_eq!(records[0], (RT_ICON, 1, frame_a));
        assert_eq!(records[1], (RT_ICON, 2, frame_b));
        assert_eq!(records[2].0, RT_GROUP_ICON);
        assert_eq!(records[2].1, 1);
        // GRPICONDIR header (6 bytes) + 2 * 14 bytes = 34 bytes
        assert_eq!(records[2].2.len(), 34);
        assert_eq!(&records[2].2[..6], &[0, 0, 1, 0, 2, 0]);
        assert_eq!(&records[2].2[18..20], &1u16.to_le_bytes());
        assert_eq!(&records[2].2[32..34], &2u16.to_le_bytes());
    }

    #[test]
    fn embeds_per_monitor_v2_manifest_in_res_records() {
        let frame = vec![0x89, b'P', b'N', b'G'];
        let mut ico = Vec::new();
        ico.extend_from_slice(&0u16.to_le_bytes());
        ico.extend_from_slice(&1u16.to_le_bytes());
        ico.extend_from_slice(&1u16.to_le_bytes());
        let off = 6 + 16;
        ico.extend_from_slice(&[16, 16, 0, 0, 1, 0, 32, 0]);
        ico.extend_from_slice(&(frame.len() as u32).to_le_bytes());
        ico.extend_from_slice(&(off as u32).to_le_bytes());
        ico.extend_from_slice(&frame);

        let manifest = build_app_manifest("0.17.0-rc.1");
        let res = encode_ico_and_manifest_to_res(&ico, manifest.as_bytes()).expect("encode .res");
        assert_eq!(res.len() % 4, 0);

        let mut cursor = 32usize;
        let mut records = Vec::new();
        while cursor < res.len() {
            assert_eq!(cursor % 4, 0);
            let data_size =
                u32::from_le_bytes(res[cursor..cursor + 4].try_into().unwrap()) as usize;
            let type_id = u16::from_le_bytes(res[cursor + 10..cursor + 12].try_into().unwrap());
            let name_id = u16::from_le_bytes(res[cursor + 14..cursor + 16].try_into().unwrap());
            let payload = res[cursor + 32..cursor + 32 + data_size].to_vec();
            records.push((type_id, name_id, payload));
            cursor += 32 + data_size + (4 - (data_size % 4)) % 4;
        }

        let manifest_rec = records
            .iter()
            .find(|(t, n, _)| *t == RT_MANIFEST && *n == 1)
            .expect("RT_MANIFEST (24, ID=1) record must be embedded");
        let xml = std::str::from_utf8(&manifest_rec.2).expect("manifest UTF-8");
        assert!(xml.contains(r#"version="0.17.0.0""#));
        assert!(xml.contains(r#"level="asInvoker""#));
        assert!(xml.contains("<dpiAware xmlns=\"http://schemas.microsoft.com/SMI/2005/WindowsSettings\">true/pm</dpiAware>"));
        assert!(xml.contains("<dpiAwareness xmlns=\"http://schemas.microsoft.com/SMI/2016/WindowsSettings\">PerMonitorV2, PerMonitor</dpiAwareness>"));
        assert!(xml.contains("{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"));
    }
}
