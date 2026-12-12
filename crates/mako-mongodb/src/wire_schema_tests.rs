#[test]
fn captured_duplicate_schemas_reach_command_parsers() {
    let mut count = 0;
    let mut sequences = 0;
    for (index, line) in include_str!("../tests/fixtures/schema_duplicate_context_frames.hex")
        .lines()
        .enumerate()
    {
        let frame: Vec<u8> = line
            .as_bytes()
            .chunks_exact(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect();
        let request = crate::wire::decode(&frame)
            .unwrap_or_else(|error| panic!("captured command {index}: {error}"));
        assert!(
            request.command_error.is_none(),
            "captured command {index}: {:?}",
            request.command_error
        );
        assert!(!request.command.is_empty(), "captured command {index}");
        sequences += usize::from(request.has_document_sequences);
        count += 1;
    }
    assert_eq!(count, 2160);
    assert_eq!(sequences, 864);
}
