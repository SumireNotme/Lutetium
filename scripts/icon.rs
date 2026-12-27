//! Emit a minimal Win32 .res without an external resource compiler.
use std::{env, fs, path::PathBuf};
fn words(buf: &mut Vec<u8>, fields: &[u16]) {
    for v in fields {
        buf.extend_from_slice(&v.to_le_bytes());
    }
}
fn entry(buf: &mut Vec<u8>, kind: u16, id: u16, body: &[u8]) {
    buf.extend_from_slice(&(body.len() as u32).to_le_bytes());
    words(
        buf,
        &[
            32,
            0,
            65535,
            kind,
            65535,
            id,
            0,
            0,
            if kind == 0 { 0 } else { 0x1030 },
            0,
            0,
            0,
            0,
            0,
        ],
    );
    buf.extend_from_slice(body);
    while !buf.len().is_multiple_of(4) {
        buf.push(0)
    }
}
// VS_VERSION_INFO uses byte counts for binary values, UTF-16 units for strings,
// and DWORD alignment between blocks. Derive both binaries' identities from Cargo.
fn version_info() -> Vec<u8> {
    fn block(key: &str, value: &[u16], text: bool, children: &[Vec<u8>]) -> Vec<u8> {
        let mut data = Vec::new();
        let size = if text { value.len() } else { value.len() * 2 };
        words(&mut data, &[0, size as u16, text as u16]);
        for unit in key.encode_utf16().chain([0]) {
            data.extend_from_slice(&unit.to_le_bytes());
        }
        data.resize(data.len().next_multiple_of(4), 0);
        words(&mut data, value);
        for child in children {
            data.resize(data.len().next_multiple_of(4), 0);
            data.extend_from_slice(child);
        }
        let len = u16::try_from(data.len()).unwrap();
        data[..2].copy_from_slice(&len.to_le_bytes());
        data
    }
    let version = env::var("CARGO_PKG_VERSION").unwrap();
    let mut parts = version.split('.').map(|s| s.parse::<u16>().unwrap());
    let major = parts.next().unwrap();
    let minor = parts.next().unwrap();
    let patch = parts.next().unwrap();
    let engine = env::var("CARGO_PKG_NAME").unwrap() == "lutetium-engine";
    let fields = [
        ("ProductName", "Lutetium"),
        ("ProductVersion", &version),
        ("FileVersion", &version),
        (
            "FileDescription",
            if engine {
                "Lutetium Engine"
            } else {
                "Lutetium"
            },
        ),
        (
            "OriginalFilename",
            if engine {
                "lutetium-engine.exe"
            } else {
                "Lutetium.exe"
            },
        ),
    ];
    let strings: Vec<_> = fields
        .into_iter()
        .map(|(key, value)| {
            let wide: Vec<_> = value.encode_utf16().chain([0]).collect();
            block(key, &wide, true, &[])
        })
        .collect();
    let table = block("040904B0", &[], true, &strings);
    let lang = block("Translation", &[0x409, 1200], false, &[]);
    let fixed = [
        0x04bd, 0xfeef, 0, 1, minor, major, 0, patch, minor, major, 0, patch, 0x3f, 0, 0, 0, 4, 4,
        1, 0, 0, 0, 0, 0, 0, 0,
    ];
    block(
        "VS_VERSION_INFO",
        &fixed,
        false,
        &[
            block("StringFileInfo", &[], true, &[table]),
            block("VarFileInfo", &[], true, &[lang]),
        ],
    )
}
pub fn main() {
    let mut res = vec![];
    entry(&mut res, 0, 0, &[]);
    entry(&mut res, 16, 1, &version_info());
    let sizes = [16u16, 32, 48, 64];
    let mut group = vec![];
    words(&mut group, &[0, 1, sizes.len() as u16]);
    for (i, n) in sizes.into_iter().enumerate() {
        let id = i as u16 + 1;
        let mut bmp = vec![];
        words(
            &mut bmp,
            &[
                40,
                0,
                n,
                0,
                n * 2,
                0,
                1,
                32,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
            ],
        );
        for row in 0..n {
            for col in 0..n {
                let x = (col as f32 + 0.5) / n as f32;
                let y = 1.0 - (row as f32 + 0.5) / n as f32;
                let dx = (x - 0.5).abs() - 0.24;
                let dy = (y - 0.5).abs() - 0.24;
                let distance = (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt() - 0.22;
                let a = (0.5 - distance * n as f32).clamp(0.0, 1.0);
                let ink = (0.30..0.71).contains(&x)
                    && (0.22..0.78).contains(&y)
                    && (y > 0.63 || x < 0.45);
                let rgb = if ink { [255, 255, 255] } else { [150, 112, 0] };
                bmp.extend_from_slice(&[rgb[0], rgb[1], rgb[2], (a * 255.) as u8]);
            }
        }
        bmp.resize(bmp.len() + usize::from(n.div_ceil(32) * 4 * n), 0);
        entry(&mut res, 3, id, &bmp);
        words(
            &mut group,
            &[n | (n << 8), 0, 1, 32, bmp.len() as u16, 0, id],
        );
    }
    entry(&mut res, 14, 1, &group);
    let path = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("lutetium.res");
    fs::write(&path, res).unwrap();
    println!("cargo:rustc-link-arg={}", path.display());
    println!("cargo:rerun-if-changed=../../scripts/icon.rs");
}
