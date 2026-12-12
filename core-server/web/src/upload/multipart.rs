use axum::body::Body;
use bytes::{Buf, Bytes, BytesMut};
use http_body_util::BodyExt;
use memchr::memmem;

#[derive(Debug)]
pub(crate) enum MultipartError {
    Malformed(&'static str),
    HeadersTooLarge,
    Body(axum::Error),
}

#[derive(Debug, Clone, Default)]
pub(crate) struct PartHeaders {
    pub(crate) name: Option<String>,
    pub(crate) file_name: Option<String>,
    pub(crate) content_type: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Preamble,
    Headers,
    Data,
    End,
}

pub(crate) struct MultipartReader {
    body: Body,
    buffer: BytesMut,
    delimiter: Vec<u8>,
    max_header_size: usize,
    state: State,
    eof: bool,
}

impl MultipartReader {
    pub(crate) fn new(body: Body, boundary: &str, max_header_size: usize) -> Self {
        let mut delimiter = b"\r\n--".to_vec();
        delimiter.extend_from_slice(boundary.as_bytes());
        Self {
            body,
            buffer: BytesMut::new(),
            delimiter,
            max_header_size,
            state: State::Preamble,
            eof: false,
        }
    }

    async fn fill(&mut self) -> Result<bool, MultipartError> {
        if self.eof {
            return Ok(false);
        }
        loop {
            match self.body.frame().await {
                None => {
                    self.eof = true;
                    return Ok(false);
                }
                Some(Ok(frame)) => {
                    if let Ok(data) = frame.into_data()
                        && !data.is_empty()
                    {
                        self.buffer.extend_from_slice(&data);
                        return Ok(true);
                    }
                }
                Some(Err(error)) => return Err(MultipartError::Body(error)),
            }
        }
    }

    async fn skip_preamble(&mut self) -> Result<(), MultipartError> {
        let first = self.delimiter[2..].to_vec();
        loop {
            if self.buffer.starts_with(&first) {
                self.buffer.advance(first.len());
                return Ok(());
            }
            if let Some(index) = memmem::find(&self.buffer, &self.delimiter) {
                self.buffer.advance(index + self.delimiter.len());
                return Ok(());
            }
            if self.buffer.len() > self.max_header_size {
                return Err(MultipartError::Malformed(
                    "the multipart body does not start with its boundary",
                ));
            }
            if !self.fill().await? {
                return Err(MultipartError::Malformed(
                    "the multipart body has no opening boundary",
                ));
            }
        }
    }

    async fn after_delimiter(&mut self) -> Result<bool, MultipartError> {
        loop {
            let padding = self
                .buffer
                .iter()
                .take_while(|b| **b == b' ' || **b == b'\t')
                .count();
            if self.buffer.len() >= padding + 2 {
                let marker = &self.buffer[padding..padding + 2];
                if marker == b"--" {
                    self.state = State::End;
                    return Ok(false);
                }
                if marker == b"\r\n" {
                    self.buffer.advance(padding + 2);
                    self.state = State::Headers;
                    return Ok(true);
                }
                return Err(MultipartError::Malformed(
                    "a multipart boundary is followed by unexpected bytes",
                ));
            }
            if padding > 64 {
                return Err(MultipartError::Malformed(
                    "excessive padding after a boundary",
                ));
            }
            if !self.fill().await? {
                return Err(MultipartError::Malformed("the multipart body ends early"));
            }
        }
    }

    pub(crate) async fn next_part(&mut self) -> Result<Option<PartHeaders>, MultipartError> {
        if self.state == State::Preamble {
            self.skip_preamble().await?;
            if !self.after_delimiter().await? {
                return Ok(None);
            }
        }
        while self.state == State::Data {
            while self.read_chunk().await?.is_some() {}
        }
        match self.state {
            State::Headers => self.read_headers().await.map(Some),
            _ => Ok(None),
        }
    }

    async fn read_headers(&mut self) -> Result<PartHeaders, MultipartError> {
        loop {
            if self.buffer.starts_with(b"\r\n") {
                self.buffer.advance(2);
                self.state = State::Data;
                return Ok(PartHeaders::default());
            }
            if let Some(end) = memmem::find(&self.buffer, b"\r\n\r\n") {
                if end > self.max_header_size {
                    return Err(MultipartError::HeadersTooLarge);
                }
                let raw = self.buffer.split_to(end + 4);
                self.state = State::Data;
                return parse_headers(&raw[..end]);
            }
            if self.buffer.len() > self.max_header_size {
                return Err(MultipartError::HeadersTooLarge);
            }
            if !self.fill().await? {
                return Err(MultipartError::Malformed(
                    "the multipart body ends inside part headers",
                ));
            }
        }
    }

    pub(crate) async fn read_chunk(&mut self) -> Result<Option<Bytes>, MultipartError> {
        if self.state != State::Data {
            return Ok(None);
        }
        loop {
            if let Some(index) = memmem::find(&self.buffer, &self.delimiter) {
                if index > 0 {
                    return Ok(Some(self.buffer.split_to(index).freeze()));
                }
                self.buffer.advance(self.delimiter.len());
                self.after_delimiter().await?;
                return Ok(None);
            }
            let keep = self.delimiter.len() - 1;
            if self.buffer.len() > keep {
                let emit = self.buffer.len() - keep;
                return Ok(Some(self.buffer.split_to(emit).freeze()));
            }
            if !self.fill().await? {
                return Err(MultipartError::Malformed(
                    "the multipart body ends inside a part",
                ));
            }
        }
    }
}

fn parse_headers(raw: &[u8]) -> Result<PartHeaders, MultipartError> {
    let text = std::str::from_utf8(raw)
        .map_err(|_| MultipartError::Malformed("part headers are not valid UTF-8"))?;
    let mut headers = PartHeaders::default();
    let mut disposition_seen = false;
    for line in text.split("\r\n") {
        let Some((name, value)) = line.split_once(':') else {
            return Err(MultipartError::Malformed("a part header has no `:`"));
        };
        let name = name.trim();
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-disposition") {
            if disposition_seen {
                return Err(MultipartError::Malformed(
                    "a part has more than one Content-Disposition header",
                ));
            }
            disposition_seen = true;
            let (kind, params) = parse_parameters(value)?;
            if !kind.eq_ignore_ascii_case("form-data") {
                return Err(MultipartError::Malformed(
                    "a part's Content-Disposition is not `form-data`",
                ));
            }
            let mut extended: Option<String> = None;
            for (key, value) in params {
                match key.to_ascii_lowercase().as_str() {
                    "name" => headers.name = Some(value),
                    "filename" => headers.file_name = Some(value),
                    "filename*" => extended = decode_extended(&value),
                    _ => {}
                }
            }
            if extended.is_some() {
                headers.file_name = extended;
            }
        } else if name.eq_ignore_ascii_case("content-type") {
            headers.content_type = Some(value.to_owned());
        }
    }
    if !disposition_seen {
        return Err(MultipartError::Malformed(
            "a part has no Content-Disposition header",
        ));
    }
    Ok(headers)
}

type Parameters = (String, Vec<(String, String)>);

fn parse_parameters(value: &str) -> Result<Parameters, MultipartError> {
    let mut chars = value.char_indices().peekable();
    let mut kind = String::new();
    while let Some((_, c)) = chars.peek().copied() {
        if c == ';' {
            break;
        }
        kind.push(c);
        chars.next();
    }
    let mut params = Vec::new();
    loop {
        while matches!(chars.peek(), Some((_, ';' | ' ' | '\t'))) {
            chars.next();
        }
        if chars.peek().is_none() {
            break;
        }
        let mut key = String::new();
        while let Some((_, c)) = chars.peek().copied() {
            if c == '=' || c == ';' {
                break;
            }
            key.push(c);
            chars.next();
        }
        let key = key.trim().to_owned();
        if chars.peek().map(|(_, c)| *c) != Some('=') {
            if key.is_empty() {
                break;
            }
            params.push((key, String::new()));
            continue;
        }
        chars.next();
        while matches!(chars.peek(), Some((_, ' ' | '\t'))) {
            chars.next();
        }
        let mut value = String::new();
        if chars.peek().map(|(_, c)| *c) == Some('"') {
            chars.next();
            let mut closed = false;
            while let Some((_, c)) = chars.next() {
                match c {
                    '\\' => {
                        if let Some((_, escaped)) = chars.next() {
                            value.push(escaped);
                        }
                    }
                    '"' => {
                        closed = true;
                        break;
                    }
                    other => value.push(other),
                }
            }
            if !closed {
                return Err(MultipartError::Malformed(
                    "an unterminated quoted string in Content-Disposition",
                ));
            }
        } else {
            while let Some((_, c)) = chars.peek().copied() {
                if c == ';' {
                    break;
                }
                value.push(c);
                chars.next();
            }
            value = value.trim().to_owned();
        }
        params.push((key, value));
    }
    Ok((kind.trim().to_owned(), params))
}

fn decode_extended(value: &str) -> Option<String> {
    let mut parts = value.splitn(3, '\'');
    let charset = parts.next()?;
    let _language = parts.next()?;
    let encoded = parts.next()?;
    if !charset.eq_ignore_ascii_case("utf-8") {
        return None;
    }
    let bytes: Vec<u8> = percent_decode(encoded)?;
    String::from_utf8(bytes).ok()
}

fn percent_decode(text: &str) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let hex = std::str::from_utf8(bytes.get(index + 1..index + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    Some(out)
}

pub(crate) fn boundary(content_type: &str) -> Option<String> {
    let (kind, params) = parse_parameters(content_type).ok()?;
    if !kind.eq_ignore_ascii_case("multipart/form-data") {
        return None;
    }
    let boundary = params
        .into_iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("boundary"))
        .map(|(_, v)| v)?;
    let valid = !boundary.is_empty()
        && boundary.len() <= 70
        && boundary
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"'()+_,-./:=? ".contains(&b));
    valid.then_some(boundary)
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn parts(
        body: &[u8],
        chunk: usize,
    ) -> Result<Vec<(PartHeaders, Vec<u8>)>, MultipartError> {
        let chunks: Vec<Result<Bytes, std::io::Error>> = body
            .chunks(chunk)
            .map(|c| Ok(Bytes::copy_from_slice(c)))
            .collect();
        let body = Body::from_stream(futures_util::stream::iter(chunks));
        let mut reader = MultipartReader::new(body, "XyZ", 1024);
        let mut out = Vec::new();
        while let Some(headers) = reader.next_part().await? {
            let mut data = Vec::new();
            while let Some(chunk) = reader.read_chunk().await? {
                data.extend_from_slice(&chunk);
            }
            out.push((headers, data));
        }
        Ok(out)
    }

    const SAMPLE: &[u8] = b"preamble\r\n--XyZ\r\nContent-Disposition: form-data; name=\"data\"\r\n\r\n{\"a\":1}\r\n--XyZ\r\nContent-Disposition: form-data; name=\"f\"; filename=\"a\\\"b.txt\"; filename*=UTF-8''%C3%A9t%C3%A9.txt\r\nContent-Type: text/plain\r\n\r\nline1\r\n--XyY\r\n--XyZ--\r\nepilogue";

    #[tokio::test]
    async fn parses_parts_across_chunk_sizes() {
        for chunk in [1, 2, 3, 7, 64, 4096] {
            let parts = parts(SAMPLE, chunk).await.expect("parse");
            assert_eq!(parts.len(), 2, "chunk {chunk}");
            assert_eq!(parts[0].0.name.as_deref(), Some("data"));
            assert_eq!(parts[0].1, b"{\"a\":1}");
            assert_eq!(parts[1].0.file_name.as_deref(), Some("été.txt"));
            assert_eq!(parts[1].0.content_type.as_deref(), Some("text/plain"));
            assert_eq!(parts[1].1, b"line1\r\n--XyY");
        }
    }

    #[tokio::test]
    async fn rejects_truncated_and_oversized_headers() {
        assert!(matches!(
            parts(
                b"--XyZ\r\nContent-Disposition: form-data; name=\"a\"\r\n\r\nabc",
                4
            )
            .await,
            Err(MultipartError::Malformed(_))
        ));
        let mut big = b"--XyZ\r\nContent-Disposition: form-data; name=\"".to_vec();
        big.extend(std::iter::repeat_n(b'a', 4096));
        big.extend_from_slice(b"\"\r\n\r\nx\r\n--XyZ--");
        assert!(matches!(
            parts(&big, 512).await,
            Err(MultipartError::HeadersTooLarge)
        ));
    }

    #[test]
    fn extracts_boundary() {
        assert_eq!(
            boundary("multipart/form-data; boundary=\"abc def\"").as_deref(),
            Some("abc def")
        );
        assert_eq!(boundary("application/json"), None);
        assert_eq!(boundary("multipart/form-data"), None);
    }
}
