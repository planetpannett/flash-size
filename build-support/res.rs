// Shared by build.rs and setup/build.rs (pulled in with `include!`).
//
// Writes a compiled Windows resource (.res) file directly, so the build
// doesn't need rc.exe or the Windows SDK: the icon, version details and,
// optionally, an application manifest.

#[allow(dead_code)]
mod res {
    const RT_ICON: u16 = 3;
    const RT_GROUP_ICON: u16 = 14;
    const RT_VERSION: u16 = 16;
    const RT_MANIFEST: u16 = 24;
    const LANG_EN_US: u16 = 0x0409;

    pub struct Info<'a> {
        pub version: &'a str,
        pub description: &'a str,
        pub internal_name: &'a str,
        pub original_filename: &'a str,
        pub manifest: Option<&'a str>,
    }

    pub fn build(ico: &[u8], info: &Info) -> Vec<u8> {
        let mut res = Vec::new();
        // A .res file always starts with an empty 32-byte entry.
        push_entry(&mut res, 0, 0, &[], 0, 0);

        let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
        let mut group = Vec::new();
        group.extend_from_slice(&0u16.to_le_bytes());
        group.extend_from_slice(&1u16.to_le_bytes());
        group.extend_from_slice(&(count as u16).to_le_bytes());
        for i in 0..count {
            let e = &ico[6 + i * 16..6 + (i + 1) * 16];
            let size = u32::from_le_bytes([e[8], e[9], e[10], e[11]]) as usize;
            let offset = u32::from_le_bytes([e[12], e[13], e[14], e[15]]) as usize;
            let id = (i + 1) as u16;
            push_entry(&mut res, RT_ICON, id, &ico[offset..offset + size], 0x1010, LANG_EN_US);
            group.extend_from_slice(&e[0..4]);
            group.extend_from_slice(&1u16.to_le_bytes());
            group.extend_from_slice(&32u16.to_le_bytes());
            group.extend_from_slice(&(size as u32).to_le_bytes());
            group.extend_from_slice(&id.to_le_bytes());
        }
        push_entry(&mut res, RT_GROUP_ICON, 1, &group, 0x1030, LANG_EN_US);
        push_entry(&mut res, RT_VERSION, 1, &version_info(info), 0x0030, LANG_EN_US);
        if let Some(m) = info.manifest {
            push_entry(&mut res, RT_MANIFEST, 1, m.as_bytes(), 0x0030, LANG_EN_US);
        }
        res
    }

    fn pad4(v: &mut Vec<u8>) {
        while v.len() % 4 != 0 {
            v.push(0);
        }
    }

    fn push_entry(res: &mut Vec<u8>, kind: u16, name: u16, data: &[u8], flags: u16, lang: u16) {
        res.extend_from_slice(&(data.len() as u32).to_le_bytes());
        res.extend_from_slice(&32u32.to_le_bytes());
        res.extend_from_slice(&0xFFFFu16.to_le_bytes());
        res.extend_from_slice(&kind.to_le_bytes());
        res.extend_from_slice(&0xFFFFu16.to_le_bytes());
        res.extend_from_slice(&name.to_le_bytes());
        res.extend_from_slice(&0u32.to_le_bytes());
        res.extend_from_slice(&flags.to_le_bytes());
        res.extend_from_slice(&lang.to_le_bytes());
        res.extend_from_slice(&0u32.to_le_bytes());
        res.extend_from_slice(&0u32.to_le_bytes());
        res.extend_from_slice(data);
        pad4(res);
    }

    fn wide(s: &str) -> Vec<u8> {
        s.encode_utf16()
            .chain(std::iter::once(0))
            .flat_map(|c| c.to_le_bytes())
            .collect()
    }

    fn node(key: &str, value: &[u8], value_len: u16, text: bool, children: &[Vec<u8>]) -> Vec<u8> {
        let mut v = vec![0u8, 0];
        v.extend_from_slice(&value_len.to_le_bytes());
        v.extend_from_slice(&(text as u16).to_le_bytes());
        v.extend_from_slice(&wide(key));
        pad4(&mut v);
        v.extend_from_slice(value);
        for c in children {
            pad4(&mut v);
            v.extend_from_slice(c);
        }
        let len = v.len() as u16;
        v[0..2].copy_from_slice(&len.to_le_bytes());
        v
    }

    fn version_info(info: &Info) -> Vec<u8> {
        let mut parts = info
            .version
            .split(|c: char| !c.is_ascii_digit())
            .filter(|s| !s.is_empty())
            .map(|p| p.parse::<u16>().unwrap_or(0));
        let a = parts.next().unwrap_or(0) as u32;
        let b = parts.next().unwrap_or(0) as u32;
        let c = parts.next().unwrap_or(0) as u32;
        let ms = (a << 16) | b;
        let ls = c << 16;
        let mut fixed = Vec::new();
        for d in [
            0xFEEF04BDu32,
            0x0001_0000,
            ms,
            ls,
            ms,
            ls,
            0x3F,
            0,
            0x0004_0004,
            1,
            0,
            0,
            0,
        ] {
            fixed.extend_from_slice(&d.to_le_bytes());
        }
        let ver = format!("{a}.{b}.{c}.0");
        let text = |k: &str, val: &str| {
            let w = wide(val);
            node(k, &w, (w.len() / 2) as u16, true, &[])
        };
        let table = node(
            "040904B0",
            &[],
            0,
            true,
            &[
                text("CompanyName", "Anthony Pannett"),
                text("FileDescription", info.description),
                text("FileVersion", &ver),
                text("InternalName", info.internal_name),
                text("OriginalFilename", info.original_filename),
                text("ProductName", "Flash Size"),
                text("ProductVersion", &ver),
            ],
        );
        let strings = node("StringFileInfo", &[], 0, true, &[table]);
        let var = node("Translation", &0x04B0_0409u32.to_le_bytes(), 4, false, &[]);
        let vars = node("VarFileInfo", &[], 0, true, &[var]);
        node("VS_VERSION_INFO", &fixed, 52, false, &[strings, vars])
    }
}
