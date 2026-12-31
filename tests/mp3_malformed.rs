use soundskip::mp3::Mp3Audio;

#[test]
fn hostile_byte_inputs_never_panic_or_invent_frame_boundaries() {
    let mut seed = 0x5eed_1234_u32;
    for length in (0..4096).step_by(7) {
        let mut bytes = Vec::with_capacity(length);
        for _ in 0..length {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            bytes.push(seed as u8);
        }
        if length > 10 {
            match length % 4 {
                0 => bytes[..4].copy_from_slice(&[0xff, 0xfb, 0x90, 0]),
                1 => bytes[..10].copy_from_slice(b"ID3\x04\0\0\x7f\x7f\x7f\x7f"),
                2 => bytes[..10].copy_from_slice(b"ID3\x04\0\x10\0\0\0\0"),
                _ => (),
            }
        }
        if let Ok(audio) = Mp3Audio::from_bytes(&bytes) {
            assert!(audio.frame_count() > 0);
            assert!(audio.boundary_ms(audio.frame_count()).is_ok());
            assert!(audio.boundary_ms(usize::MAX).is_err());
            assert!(audio.boundary_anchor(usize::MAX).is_err());
            assert!(audio.frame_index_for_ms(u32::MAX).is_err());
        }
    }
}

#[test]
fn every_truncated_suffix_of_a_frame_is_rejected() {
    let mut frame = vec![0; 417];
    frame[..4].copy_from_slice(&[0xff, 0xfb, 0x90, 0]);
    for end in 0..417 {
        assert!(Mp3Audio::from_bytes(&frame[..end]).is_err(), "prefix {end}");
    }
    assert_eq!(Mp3Audio::from_bytes(&frame).unwrap().frame_count(), 1);
    for byte in [0, 0x7f, 0xff] {
        let mut trailing = frame.clone();
        trailing.push(byte);
        assert!(Mp3Audio::from_bytes(&trailing).is_err());
    }
}
