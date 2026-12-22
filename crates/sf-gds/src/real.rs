use super::Error;
use sf_core::BinaryReal;

/// Decode a normalized GDS base-16 real without dropping any mantissa bits.
pub fn parse(data: [u8; 8], pos: usize) -> Result<BinaryReal, Error> {
    if data == [0; 8] {
        return Ok(BinaryReal {
            significand: 0,
            exponent: 0,
        });
    }
    if data[1] & 0xf0 == 0 {
        return Err(Error::Invalid(pos, "unnormalized REAL8".into()));
    }
    let mantissa = (u64::from_be_bytes(data) & 0x00ff_ffff_ffff_ffff) as i64;
    Ok(BinaryReal {
        significand: if data[0] & 0x80 != 0 {
            -mantissa
        } else {
            mantissa
        },
        exponent: 4 * (i16::from(data[0] & 0x7f) - 64) - 56,
    })
}

pub fn encode(value: BinaryReal) -> [u8; 8] {
    if value.significand == 0 {
        return [0; 8];
    }
    let mut bytes = value.significand.unsigned_abs().to_be_bytes();
    bytes[0] = ((value.exponent + 56) / 4 + 64) as u8;
    if value.significand < 0 {
        bytes[0] |= 0x80;
    }
    bytes
}

#[test]
fn retains_all_56_bits_and_sign() {
    for bits in [
        0,
        0x0010_0000_0000_0001,
        0xc21d_ffff_ffff_ffff,
        0x7fff_ffff_ffff_ffff,
    ] {
        let src = u64::to_be_bytes(bits);
        assert_eq!(encode(parse(src, 0).unwrap()), src);
    }
    assert!(parse([1, 0, 0, 0, 0, 0, 0, 1], 0).is_err());
}
