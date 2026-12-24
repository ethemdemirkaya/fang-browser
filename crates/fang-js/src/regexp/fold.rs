//! Which letters are the same when big and small do not matter.

/// Letters with more than two forms, or with forms that the usual functions do not know.
const GROUPS: &[&[u32]] = &[
    &[0x4B, 0x6B, 0x212A],
    &[0x53, 0x73, 0x17F],
    &[0xC5, 0xE5, 0x212B],
    &[0xB5, 0x39C, 0x3BC],
    &[0xDF, 0x1E9E],
    &[0x1C4, 0x1C5, 0x1C6],
    &[0x1C7, 0x1C8, 0x1C9],
    &[0x1CA, 0x1CB, 0x1CC],
    &[0x1F1, 0x1F2, 0x1F3],
    &[0x345, 0x399, 0x3B9, 0x1FBE],
    &[0x392, 0x3B2, 0x3D0],
    &[0x395, 0x3B5, 0x3F5],
    &[0x398, 0x3B8, 0x3D1, 0x3F4],
    &[0x39A, 0x3BA, 0x3F0],
    &[0x3A0, 0x3C0, 0x3D6],
    &[0x3A1, 0x3C1, 0x3F1],
    &[0x3A3, 0x3C2, 0x3C3],
    &[0x3A6, 0x3C6, 0x3D5],
    &[0x3A9, 0x3C9, 0x2126],
    &[0x412, 0x432, 0x1C80],
    &[0x414, 0x434, 0x1C81],
    &[0x41E, 0x43E, 0x1C82],
    &[0x421, 0x441, 0x1C83],
    &[0x422, 0x442, 0x1C84, 0x1C85],
    &[0x42A, 0x44A, 0x1C86],
    &[0x462, 0x463, 0x1C87],
    &[0x1E60, 0x1E61, 0x1E9B],
    &[0xA64A, 0xA64B, 0x1C88],
    &[0x390, 0x1FD3],
    &[0x3B0, 0x1FE3],
    &[0xFB05, 0xFB06],
];

fn single(mut all: impl Iterator<Item = char>) -> Option<u32> {
    let c = all.next()?;
    if all.next().is_some() {
        None
    } else {
        Some(c as u32)
    }
}

fn upper(c: u32) -> u32 {
    char::from_u32(c)
        .and_then(|c| single(c.to_uppercase()))
        .unwrap_or(c)
}

fn lower(c: u32) -> u32 {
    char::from_u32(c)
        .and_then(|c| single(c.to_lowercase()))
        .unwrap_or(c)
}

/// `Canonicalize`: letters are the same if this gives the same.
pub(super) fn canonical(c: u32, unicode: bool) -> u32 {
    if c < 128 {
        let small = (c as u8).is_ascii_lowercase();
        return match (unicode, small) {
            (false, true) => c - 32,
            (true, false) if (c as u8).is_ascii_uppercase() => c + 32,
            _ => c,
        };
    }
    if !unicode {
        let u = upper(c);
        // A letter outside of ASCII never becomes one inside.
        return if u < 128 || c < 0x10000 && u > 0xFFFF {
            c
        } else {
            u
        };
    }
    match c {
        // These have no simple form, or only one for Turkish.
        0x130 | 0x131 => c,
        0x1FD3 => 0x390,
        0x1FE3 => 0x3B0,
        0xFB05 => 0xFB06,
        0x1E9E => 0xDF,
        0x3F4 => 0x3B8,
        0x2126 => 0x3C9,
        0x212A => 0x6B,
        0x212B => 0xE5,
        _ => lower(upper(c)),
    }
}

/// All letters that are the same as this one, some of them maybe twice.
pub(super) fn equivalents(c: u32, unicode: bool) -> impl Iterator<Item = u32> {
    let group = if (0x20..0x41).contains(&c) {
        None
    } else {
        GROUPS.iter().find(|g| g.contains(&c))
    };
    // Greek letters with a small iota below: their capitals are 8 places further.
    let greek = match c {
        0x1F80..=0x1FAF => c ^ 8,
        0x1FB3 | 0x1FC3 | 0x1FF3 => c + 9,
        0x1FBC | 0x1FCC | 0x1FFC => c - 9,
        _ => c,
    };
    let near = [upper(c), lower(c), lower(upper(c)), upper(lower(c)), greek];
    let me = canonical(c, unicode);
    near.into_iter()
        .chain(group.into_iter().flat_map(|g| g.iter().copied()))
        .filter(move |&x| canonical(x, unicode) == me)
}

/// Letters that have another form are all below this.
pub(super) const LAST_CASED: u32 = 0x1E943;
