// An independent legacy recording fixture: neutral, P1 A + P2 right stick left, release.
pub fn fixture() -> Vec<u8> {
    let mut frames = [[0u8; 40]; 3];
    frames[1][..2].copy_from_slice(&0x100u16.to_le_bytes());
    frames[1][16..18].copy_from_slice(&(-912i16).to_le_bytes());
    recording(None, &frames)
}

pub fn recording(content: Option<&[u8]>, frames: &[[u8; 40]]) -> Vec<u8> {
    let mut data = b"RFXINPT\x01".to_vec();
    let mut id = blake3::Hasher::new();
    if let Some(bytes) = content {
        id.update(&[1]).update(bytes);
    }
    data.extend(id.finalize().as_bytes());
    data.extend(frames.as_flattened());
    data.extend(blake3::hash(&data).as_bytes());
    data
}
