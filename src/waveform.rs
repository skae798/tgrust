pub fn waveform(input: &[u8]) -> Vec<u8> {
    let input = &input[..input.len().min(256)];
    let samples: Vec<_> = (0..input.len() * 8 / 5)
        .map(|index| {
            let bit = index * 5;
            let byte = bit / 8;
            let word = u16::from(input[byte])
                | (u16::from(input.get(byte + 1).copied().unwrap_or_default()) << 8);
            ((word >> (bit % 8)) & 31) as u8
        })
        .collect();
    if samples.len() <= 48 {
        return samples;
    }
    (0..48)
        .map(|index| {
            let start = index * samples.len() / 48;
            let end = (index + 1) * samples.len() / 48;
            samples[start..end]
                .iter()
                .copied()
                .max()
                .unwrap_or_default()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waveform_decodes_cross_byte_samples_and_bounds_large_inputs() {
        assert_eq!(waveform(&[0xc1, 0xff, 0x07]), [1, 30, 31, 15]);
        assert!(waveform(&[]).is_empty());
        assert_eq!(waveform(&[255; 500]), [31; 48]);
    }
}
