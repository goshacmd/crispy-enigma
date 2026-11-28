use alloc::string::String;

// TODO: extend? better yet, make directories work with arbitrary-length filenames

const MAX_SHORT_ASCII_STRING_LENGTH: usize = 10;
#[repr(C)]
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct ShortAsciiString {
    chars: [u8; MAX_SHORT_ASCII_STRING_LENGTH],
}
impl ShortAsciiString {
    pub fn empty() -> Self {
        ShortAsciiString {
            chars: [0; MAX_SHORT_ASCII_STRING_LENGTH],
        }
    }

    pub fn from_bytes(bytes: [u8; MAX_SHORT_ASCII_STRING_LENGTH]) -> Self {
        ShortAsciiString { chars: bytes }
    }

    pub fn from_str(str: &str) -> Option<Self> {
        if str.len() >= MAX_SHORT_ASCII_STRING_LENGTH {
            return None;
        }
        let mut chars = [0; MAX_SHORT_ASCII_STRING_LENGTH];
        for (idx, char) in str.bytes().enumerate() {
            chars[idx] = char;
        }
        chars[str.len()] = b'\0';
        Some(ShortAsciiString { chars })
    }

    pub fn len(&self) -> usize {
        let mut len = 0;
        for ch in self.chars.iter() {
            if *ch == b'\0' {
                break;
            }
            len += 1;
        }
        len
    }

    pub fn to_str(&self) -> String {
        let str: String = self
            .chars
            .iter()
            .take_while(|ch| **ch != b'\0')
            .map(|ch| *ch as char)
            .collect();

        str
    }
}
