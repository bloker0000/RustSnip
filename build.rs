// writes the icon resource without rc.exe
use std::path::PathBuf;

const ICON: &str = "assets/rustsnip.ico";
const COUNT_AT: usize = 4;
const ENTRIES_AT: usize = 6;
const ENTRY_SIZE: usize = 16;
const SIZE_AT: usize = 8;
const OFFSET_AT: usize = 12;
/// RT_ICON and RT_GROUP_ICON
const ICON_TYPE: u16 = 3;
const GROUP_TYPE: u16 = 14;
/// rc.exe defaults
const ICON_FLAGS: u16 = 0x1010;
const GROUP_FLAGS: u16 = 0x1030;

fn main() {
    println!("cargo:rerun-if-changed={ICON}");
    let icon = std::fs::read(ICON).expect("the icon is in assets");
    let count = u16::from_le_bytes([icon[COUNT_AT], icon[COUNT_AT + 1]]);
    let mut group = icon[..ENTRIES_AT].to_vec();
    // a .res file starts with an empty resource
    let mut res = resource(0, 0, 0, &[]);
    for index in 0..count {
        let entry = &icon[ENTRIES_AT + index as usize * ENTRY_SIZE..][..ENTRY_SIZE];
        let size = u32_at(entry, SIZE_AT) as usize;
        let offset = u32_at(entry, OFFSET_AT) as usize;
        let id = index + 1;
        res.extend(resource(ICON_TYPE, id, ICON_FLAGS, &icon[offset..offset + size]));
        group.extend_from_slice(&entry[..OFFSET_AT]);
        group.extend_from_slice(&id.to_le_bytes());
    }
    res.extend(resource(GROUP_TYPE, 1, GROUP_FLAGS, &group));
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("cargo sets OUT_DIR")).join("icon.res");
    std::fs::write(&out, res).expect("OUT_DIR takes files");
    println!("cargo:rustc-link-arg-bins={}", out.display());
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn resource(kind: u16, id: u16, flags: u16, data: &[u8]) -> Vec<u8> {
    const HEADER_SIZE: u32 = 32;
    const NUMBERED: u16 = 0xFFFF;
    let mut out = Vec::new();
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(HEADER_SIZE.to_le_bytes());
    for part in [NUMBERED, kind, NUMBERED, id] {
        out.extend(part.to_le_bytes());
    }
    // data version, flags, language, version, characteristics
    out.extend(0u32.to_le_bytes());
    out.extend(flags.to_le_bytes());
    out.extend(0u16.to_le_bytes());
    out.extend(0u32.to_le_bytes());
    out.extend(0u32.to_le_bytes());
    out.extend(data);
    out.resize(out.len().next_multiple_of(size_of::<u32>()), 0);
    out
}
