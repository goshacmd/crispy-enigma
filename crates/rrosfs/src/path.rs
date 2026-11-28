use alloc::string::String;
use alloc::vec::Vec;

use crate::short_string::ShortAsciiString;

// TODO: escape sequences, etc - support spaces and escaped slashes inside segments
// TODO: separate variant for root dir? or something

#[derive(Debug, Clone)]
pub struct Path {
    segments: Vec<ShortAsciiString>,
}

impl Path {
    pub fn parse(path: &str) -> Result<Self, &'static str> {
        if path.len() == 0 {
            return Err("cannot parse an empty path");
        }
        if path.chars().nth(0) != Some('/') {
            return Err("path must begin with a '/'");
        }
        if path.len() == 1 && path.chars().nth(0) == Some('/') {
            return Ok(Path {
                segments: Vec::new(),
            });
        }

        let mut segments = Vec::<ShortAsciiString>::new();

        // first entry is going to be "" as it's right before the first slash
        for segment in path.split('/').skip(1) {
            if segment.len() == 0 {
                return Err("segment name cannot be empty");
            }
            let segment_str = ShortAsciiString::from_str(segment).ok_or("segment name too long")?;
            segments.push(segment_str)
        }

        Ok(Path { segments })
    }

    pub fn is_root(&self) -> bool {
        self.segments.len() == 0
    }

    pub fn segments(&self) -> &Vec<ShortAsciiString> {
        &self.segments
    }

    pub fn filename(&self) -> Option<ShortAsciiString> {
        if self.segments.len() == 0 {
            return None;
        }
        Some(self.segments[self.segments.len() - 1])
    }

    pub fn dirname(&self) -> Option<Path> {
        if self.segments.len() == 0 {
            return None;
        }
        let mut dirname_segments = self.segments.clone();
        dirname_segments.pop();
        Some(Path {
            segments: dirname_segments,
        })
    }

    pub fn dirname_and_filename(&self) -> Option<(Path, ShortAsciiString)> {
        let dirname = self.dirname()?;
        let filename = self.filename()?;
        Some((dirname, filename))
    }

    pub fn mk_append(&self, segment: ShortAsciiString) -> Self {
        let mut new_segments = self.segments.clone();
        new_segments.push(segment);
        Path {
            segments: new_segments,
        }
    }

    pub fn to_str(&self) -> String {
        let mut str = String::new();
        str.push_str("/");

        for segment in &self.segments {
            str.push_str(&segment.to_str())
        }

        str
    }
}
