//! Native IronVCS protocol transport (`lit://`) for remote IronVCS repositories
//!
//! The `lit://` protocol is IronVCS's native transport using TCP connections
//! with newline-delimited JSON framing. The server side is provided by
//! `lit serve --daemon`, which accepts TCP connections on the configured
//! port (default 9418) and processes the same JSON API as the stdio and
//! HTTP modes.

use crate::core::{Object, ObjectHash};
use crate::network::transport::RemoteRef;
use crate::storage::ObjectStore;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::net::TcpStream;

/// Default port for the lit:// protocol
pub const DEFAULT_PORT: u16 = 9418;

/// Check whether a URL uses the lit:// transport
pub fn is_lit_url(url: &str) -> bool {
    scheme_prefix(url).is_some()
}

/// The native-transport schemes, new name first.
///
/// `ironvcs://` is what the project writes now; `lit://` is the same protocol
/// under its former name and is still accepted, because a remote URL lives in
/// someone else's `.ironvcs/remotes` file, in a CI job, or in a wiki page, and
/// a scheme that stops resolving breaks all of them at once with nothing to
/// point at. The bytes on the wire are identical -- only the spelling in front
/// of `://` differs -- so there is no version negotiation to do.
pub const SCHEMES: [&str; 2] = ["ironvcs://", "lit://"];

/// Which scheme prefix `url` carries, if either.
pub fn scheme_prefix(url: &str) -> Option<&'static str> {
    SCHEMES.iter().copied().find(|s| url.starts_with(s))
}

/// Parsed lit:// URL components
#[derive(Debug, Clone)]
pub struct LitUrl {
    pub host: String,
    pub port: u16,
    pub path: String,
}

/// Parse a `lit://host[:port]/path` URL into its components
pub fn parse_lit_url(url: &str) -> Result<LitUrl, String> {
    let scheme = scheme_prefix(url).ok_or_else(|| {
        format!(
            "Not an IronVCS native-transport URL (expected {} or {}): {}",
            SCHEMES[0], SCHEMES[1], url
        )
    })?;
    let rest = &url[scheme.len()..];

    let (hostport, path) = rest
        .split_once('/')
        .ok_or_else(|| format!("Invalid {} URL (missing path): {}", scheme, url))?;

    let (host, port) = if let Some((h, p)) = hostport.split_once(':') {
        let port_num = p
            .parse::<u16>()
            .map_err(|_| format!("Invalid port in {} URL: {}", scheme, p))?;
        (h.to_string(), port_num)
    } else {
        (hostport.to_string(), DEFAULT_PORT)
    };

    if host.is_empty() {
        return Err(format!("Empty host in {} URL: {}", scheme, url));
    }

    Ok(LitUrl {
        host,
        port,
        path: format!("/{}", path),
    })
}

/// A TCP connection to a remote `lit serve --daemon` instance
pub struct LitConnection {
    reader: BufReader<TcpStream>,
    writer: BufWriter<TcpStream>,
}

impl LitConnection {
    /// Connect to a remote lit:// daemon
    pub fn open(parsed: &LitUrl) -> Result<Self, String> {
        let addr = format!("{}:{}", parsed.host, parsed.port);
        let stream = TcpStream::connect(&addr)
            .map_err(|e| format!("Failed to connect to lit://{}: {}", addr, e))?;

        let reader_stream = stream
            .try_clone()
            .map_err(|e| format!("Failed to clone TCP stream: {}", e))?;

        Ok(LitConnection {
            reader: BufReader::new(reader_stream),
            writer: BufWriter::new(stream),
        })
    }

    /// Connect to a local daemon (for testing)
    pub fn open_local(port: u16) -> Result<Self, String> {
        let addr = format!("127.0.0.1:{}", port);
        let stream = TcpStream::connect(&addr)
            .map_err(|e| format!("Failed to connect to lit daemon at {}: {}", addr, e))?;

        let reader_stream = stream
            .try_clone()
            .map_err(|e| format!("Failed to clone TCP stream: {}", e))?;

        Ok(LitConnection {
            reader: BufReader::new(reader_stream),
            writer: BufWriter::new(stream),
        })
    }

    /// Send a request and read the response
    fn request(
        &mut self,
        method: &str,
        path: &str,
        body: &str,
    ) -> Result<(u16, serde_json::Value), String> {
        let req = serde_json::json!({
            "method": method,
            "path": path,
            "body": body,
        });
        writeln!(self.writer, "{}", req)
            .map_err(|e| format!("Failed to write to lit:// connection: {}", e))?;
        self.writer
            .flush()
            .map_err(|e| format!("Failed to flush lit:// connection: {}", e))?;

        let mut line = String::new();
        self.reader
            .read_line(&mut line)
            .map_err(|e| format!("Failed to read from lit:// connection: {}", e))?;

        if line.is_empty() {
            return Err("lit:// connection closed unexpectedly".to_string());
        }

        let resp: serde_json::Value = serde_json::from_str(line.trim())
            .map_err(|e| format!("Invalid JSON from lit:// connection: {}", e))?;

        let status = resp.get("status").and_then(|v| v.as_u64()).unwrap_or(500) as u16;

        let body_str = resp.get("body").and_then(|v| v.as_str()).unwrap_or("{}");

        let body_json: serde_json::Value =
            serde_json::from_str(body_str).unwrap_or_else(|_| serde_json::json!({"raw": body_str}));

        Ok((status, body_json))
    }
}

/// Check response status and extract error messages
fn check_status(status: u16, body: &serde_json::Value) -> Result<(), String> {
    if status >= 400 {
        let msg = body
            .get("error")
            .and_then(|e| e.get("message"))
            .and_then(|m| m.as_str())
            .or_else(|| body.get("raw").and_then(|v| v.as_str()))
            .unwrap_or("Unknown error");
        Err(format!("lit:// transport error ({}): {}", status, msg))
    } else {
        Ok(())
    }
}

/// List refs from a remote server via lit:// connection
pub fn list_refs_lit(conn: &mut LitConnection, kind: &str) -> Result<Vec<RemoteRef>, String> {
    let path = format!("/api/v1/transport/refs?kind={}", kind);
    let (status, body) = conn.request("GET", &path, "")?;
    check_status(status, &body)?;

    let refs = body
        .get("refs")
        .and_then(|v| v.as_array())
        .ok_or("Invalid refs response from lit://")?;

    let mut result = Vec::new();
    for r in refs {
        let kind = r.get("kind").and_then(|v| v.as_str()).unwrap_or("heads");
        let name = r
            .get("name")
            .and_then(|v| v.as_str())
            .ok_or("Missing ref name")?;
        let hash = r
            .get("hash")
            .and_then(|v| v.as_str())
            .ok_or("Missing ref hash")?;
        result.push(RemoteRef {
            kind: kind.to_string(),
            name: name.to_string(),
            hash: hash.to_string(),
        });
    }
    Ok(result)
}

/// Read a branch ref from a remote server via lit:// connection
pub fn read_ref_lit(conn: &mut LitConnection, branch: &str) -> Result<String, String> {
    let path = format!("/api/v1/transport/refs/heads/{}", branch);
    let (status, body) = conn.request("GET", &path, "")?;
    check_status(status, &body)?;
    body.get("hash")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .ok_or("Missing hash in lit:// response".to_string())
}

/// Read HEAD from a remote server via lit:// connection
pub fn read_head_lit(conn: &mut LitConnection) -> Result<String, String> {
    let (status, body) = conn.request("GET", "/api/v1/transport/head", "")?;
    check_status(status, &body)?;
    body.get("head")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .ok_or("Missing head in lit:// response".to_string())
}

/// Update a branch ref on a remote server via lit:// connection
pub fn update_ref_lit(
    conn: &mut LitConnection,
    branch: &str,
    hash: &str,
    force: bool,
) -> Result<(), String> {
    let path = format!("/api/v1/transport/refs/heads/{}", branch);
    let body = serde_json::json!({"hash": hash, "force": force}).to_string();
    let (status, resp) = conn.request("PUT", &path, &body)?;
    check_status(status, &resp)
}

/// Negotiate which objects are needed via lit:// connection
pub fn negotiate_lit(
    conn: &mut LitConnection,
    wants: &[String],
    haves: &[String],
) -> Result<Vec<ObjectHash>, String> {
    negotiate_lit_with_depth(conn, wants, haves, None)
}

/// Negotiate which objects are needed via lit:// connection with an optional depth bound.
pub fn negotiate_lit_with_depth(
    conn: &mut LitConnection,
    wants: &[String],
    haves: &[String],
    depth: Option<usize>,
) -> Result<Vec<ObjectHash>, String> {
    let mut payload = serde_json::json!({"wants": wants, "haves": haves});
    if let Some(d) = depth {
        payload["depth"] = serde_json::json!(d);
    }
    let body = payload.to_string();
    let (status, resp) = conn.request("POST", "/api/v1/transport/negotiate", &body)?;
    check_status(status, &resp)?;

    let needed = resp
        .get("needed")
        .and_then(|v| v.as_array())
        .ok_or("Invalid negotiate response from lit://")?;

    Ok(needed
        .iter()
        .filter_map(|v| v.as_str())
        .map(|s| ObjectHash::from_hex(s.to_string()))
        .collect())
}

/// Download objects from a remote server via lit:// connection
pub fn download_objects_lit(
    conn: &mut LitConnection,
    local_store: &ObjectStore,
    hashes: &[ObjectHash],
) -> Result<usize, String> {
    let mut count = 0;
    for hash in hashes {
        if local_store.exists(hash) {
            continue;
        }
        let path = format!("/api/v1/transport/objects/{}", hash.as_str());
        let (status, body) = conn.request("GET", &path, "")?;
        check_status(status, &body)?;

        let b64_data = body
            .get("data")
            .and_then(|v| v.as_str())
            .ok_or("Missing object data in lit:// response")?;

        let compressed = crate::base64::decode(b64_data)?;

        use std::io::Read as _;
        let mut decoder = flate2::read::ZlibDecoder::new(&compressed[..]);
        let mut raw = Vec::new();
        decoder
            .read_to_end(&mut raw)
            .map_err(|e| format!("Decompress error: {}", e))?;

        let obj = Object::from_bytes(&raw)?;
        local_store.write_existing(&obj, hash.as_str())?;
        count += 1;
    }
    Ok(count)
}

/// Upload objects from a local store to a remote server via lit:// connection
pub fn upload_objects_lit(
    conn: &mut LitConnection,
    local_store: &ObjectStore,
    hashes: &[ObjectHash],
) -> Result<usize, String> {
    let mut total = 0;
    for chunk in hashes.chunks(50) {
        let mut objects_json = Vec::new();
        for hash in chunk {
            let obj = local_store.read(hash)?;
            let data = obj.to_bytes();
            use std::io::Write as _;
            let mut encoder =
                flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
            encoder
                .write_all(&data)
                .map_err(|e| format!("Compress error: {}", e))?;
            let compressed = encoder
                .finish()
                .map_err(|e| format!("Compress error: {}", e))?;
            let b64 = crate::base64::encode(&compressed);
            objects_json.push(serde_json::json!({"hash": hash.as_str(), "data": b64}));
        }

        let body = serde_json::json!({"objects": objects_json}).to_string();
        let (status, resp) = conn.request("POST", "/api/v1/transport/objects", &body)?;
        check_status(status, &resp)?;
        total += resp.get("written").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    }
    Ok(total)
}

#[cfg(test)]
mod absence_wording_tests {
    use crate::network::transport::ref_error_means_absent;

    /// See the equivalent test in `https.rs`: `push` classifies this wording,
    /// so the wording is pinned where it is written.
    #[test]
    fn a_404_reads_as_absent_and_a_500_does_not() {
        let absent = super::check_status(404, &serde_json::json!({"raw": "no such ref"}))
            .expect_err("404 is an error");
        assert!(ref_error_means_absent(&absent), "{}", absent);

        let broken = super::check_status(500, &serde_json::json!({"raw": "boom"}))
            .expect_err("500 is an error");
        assert!(!ref_error_means_absent(&broken), "{}", broken);
    }
}
