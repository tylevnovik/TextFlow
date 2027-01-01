//! HTTPS is opt-in. The transport cannot follow arbitrary locations returned by a server.
use crate::{ModelFile, store::check_cancel};
use anyhow::{Context, Result, bail, ensure};
use std::{io::Read, time::Duration};
use ureq::{
    Agent,
    http::Uri,
    tls::{RootCerts, TlsConfig, TlsProvider},
};

pub(crate) fn client() -> Agent {
    Agent::config_builder()
        .tls_config(
            TlsConfig::builder()
                .provider(TlsProvider::NativeTls)
                .root_certs(RootCerts::PlatformVerifier)
                .build(),
        )
        .user_agent(concat!("TextFlow/", env!("CARGO_PKG_VERSION")))
        .https_only(true)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(12)))
        .timeout_resolve(Some(Duration::from_secs(10)))
        .timeout_recv_response(Some(Duration::from_secs(40)))
        .timeout_per_read(Some(Duration::from_secs(25)))
        .build()
        .into()
}

fn approved(location: &str, origin: &str) -> Result<Uri> {
    ensure!(
        !location.starts_with("//") && !location.contains('\\') && !location.contains('#'),
        "模型下载地址无效"
    );
    let url = if location.starts_with('/') {
        format!("https://{origin}{location}")
    } else {
        location.to_owned()
    };
    let uri = url.parse::<Uri>().context("模型下载地址无效")?;
    let host = uri.authority().context("模型下载地址缺少域名")?.as_str();
    let accept = (host == "raw.githubusercontent.com"
        && uri.path().starts_with("/di404/lvdou-tts/"))
        || matches!(
            host,
            "api.nuget.org"
                | "globalcdn.nuget.org"
                | "huggingface.co"
                | "cdn-lfs.huggingface.co"
                | "cdn-lfs.hf.co"
                | "cas-bridge.xethub.hf.co"
                | "cdn-lfs-us-1.hf.co"
                | "cdn-lfs-eu-1.hf.co"
        )
        || (host.ends_with(".cdn.hf.co")
            && host.split('.').all(|part| {
                !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            }));
    ensure!(
        uri.scheme_str() == Some("https") && accept,
        "模型下载被重定向到未批准的地址，已中止。"
    );
    Ok(uri)
}

struct Stream {
    reader: Box<dyn Read>,
    /// Servers ignoring Range return 200. Discard only the already-staged
    /// prefix, preserving the cumulative digest, limits and progress.
    skip: u64,
}

fn range_skip(
    status: u16,
    offset: u64,
    size: u64,
    range: Option<&str>,
    length: Option<&str>,
) -> Result<u64> {
    ensure!(offset < size, "模型续传位置超出文件范围");
    let start = match status {
        200 => {
            ensure!(range.is_none(), "下载服务器返回了不一致的完整文件范围");
            0
        }
        206 => {
            let expected = format!("bytes {offset}-{}/{size}", size - 1);
            ensure!(
                range == Some(expected.as_str()),
                "下载服务器返回了错误的续传范围，已停止"
            );
            offset
        }
        _ => bail!("无效的模型下载状态"),
    };
    if let Some(value) = length {
        let actual = value.parse::<u64>().context("下载文件大小无效")?;
        ensure!(
            actual == size - start,
            "下载大小不符，需要 {} 字节，实际为 {} 字节。",
            size - start,
            actual
        );
    }
    Ok(offset - start)
}

fn once(agent: &Agent, f: &ModelFile, offset: u64, cancel: &dyn Fn() -> bool) -> Result<Stream> {
    // Always resolve the pinned URL again; the CDN signature can expire.
    let mut uri = approved(&f.url(), "huggingface.co")?;
    for _ in 0..5 {
        check_cancel(cancel)?;
        let host = uri.host().context("模型地址无效")?.to_owned();
        let mut request = agent
            .get(uri)
            .header(
                "Accept",
                "application/octet-stream, application/json;q=0.9, */*;q=0.1",
            )
            .header("Accept-Encoding", "identity");
        if offset > 0 {
            request = request.header("Range", format!("bytes={offset}-"));
        }
        let response = request
            .call()
            .with_context(|| format!("连接 {host} 失败。请检查网络和系统证书，也可离线导入。"))?;
        let status = response.status().as_u16();
        match status {
            200 | 206 => {
                let header =
                    |key: &str| response.headers().get(key).map(|v| v.to_str()).transpose();
                let skip = range_skip(
                    status,
                    offset,
                    f.size,
                    header("Content-Range")?,
                    header("Content-Length")?,
                )?;
                return Ok(Stream {
                    reader: Box::new(response.into_body().into_reader()),
                    skip,
                });
            }
            301 | 302 | 303 | 307 | 308 => {
                let location = response
                    .headers()
                    .get("Location")
                    .context("缺少模型重定向地址")?
                    .to_str()?;
                uri = approved(location, &host)?;
            }
            429 => bail!("模型源访问过于频繁，请稍后再试或离线导入。"),
            408 | 500 | 502 | 503 | 504 if !response.headers().contains_key("Retry-After") => {
                return Err(ureq::Error::StatusCode(status)).with_context(|| {
                    format!("{host} 暂时不可用（HTTP {status}）。请稍后重试或离线导入。")
                });
            }
            code => bail!(
                "无法从 {host} 下载 {}（HTTP {code}）。请稍后重试或离线导入。",
                f.name
            ),
        }
    }
    bail!("下载重定向次数过多，请改为离线导入。")
}

fn transient(err: &anyhow::Error) -> bool {
    matches!(
        err.downcast_ref::<ureq::Error>(),
        Some(
            ureq::Error::Io(_)
                | ureq::Error::ConnectionFailed
                | ureq::Error::Timeout(_)
                | ureq::Error::HostNotFound
                | ureq::Error::StatusCode(408 | 500 | 502 | 503 | 504)
        )
    )
}

// Retry only transport failures during this install. No persistent partial
// files, stale redirect URLs, or retries of local writes or failed digests.
struct Resuming<'a, F> {
    size: u64,
    offset: u64,
    retries: u8,
    stream: Option<Stream>,
    connect: F,
    cancel: &'a dyn Fn() -> bool,
}

impl<'a, F: FnMut(u64) -> Result<Stream>> Resuming<'a, F> {
    fn new(size: u64, cancel: &'a dyn Fn() -> bool, connect: F) -> Self {
        Self {
            size,
            cancel,
            connect,
            offset: 0,
            retries: 0,
            stream: None,
        }
    }

    fn check(&self) -> std::io::Result<()> {
        check_cancel(self.cancel).map_err(std::io::Error::other)
    }

    fn retry(&mut self, error: std::io::Error) -> std::io::Result<()> {
        if self.retries >= 2 || self.offset >= self.size {
            return Err(error);
        }
        self.stream = None;
        self.retries += 1;
        for _ in 0..5 * self.retries {
            self.check()?;
            std::thread::sleep(Duration::from_millis(50));
        }
        Ok(())
    }
}

impl<F: FnMut(u64) -> Result<Stream>> Read for Resuming<'_, F> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        use std::io::{Error, ErrorKind};
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            self.check()?;
            if self.stream.is_none() {
                match (self.connect)(self.offset) {
                    Ok(stream) => self.stream = Some(stream),
                    Err(err) if transient(&err) => {
                        self.retry(Error::other(err))?;
                        continue;
                    }
                    Err(err) => return Err(Error::other(err)),
                }
            }
            let stream = self.stream.as_mut().expect("connected");
            let skip = stream.skip;
            let n = if skip > 0 {
                skip.min(buf.len() as u64) as usize
            } else {
                buf.len()
            };
            match stream.reader.read(&mut buf[..n]) {
                Ok(0) if self.offset < self.size => {
                    self.retry(Error::new(ErrorKind::UnexpectedEof, "模型下载提前中断"))?
                }
                Ok(got) if skip > 0 => stream.skip -= got as u64,
                Ok(got) => {
                    self.offset += got as u64;
                    return Ok(got);
                }
                Err(err) => self.retry(err)?,
            }
        }
    }
}

pub(crate) fn open<'a>(
    agent: &'a Agent,
    f: &'a ModelFile,
    cancel: &'a dyn Fn() -> bool,
) -> impl Read + 'a {
    Resuming::new(f.size, cancel, move |offset| once(agent, f, offset, cancel))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ModelStore, State, model, store::transfer};
    use std::{
        cell::Cell,
        fs,
        io::{self, Cursor},
    };

    fn bytes(v: &'static [u8], skip: u64) -> Stream {
        Stream {
            reader: Box::new(Cursor::new(v)),
            skip,
        }
    }

    #[test]
    fn validates_resume_boundaries_before_accepting_a_byte() {
        assert_eq!(
            range_skip(206, 4, 9, Some("bytes 4-8/9"), Some("5")).unwrap(),
            0
        );
        assert_eq!(range_skip(200, 4, 9, None, Some("9")).unwrap(), 4);
        for bad in [
            None,
            Some("bytes 3-8/9"),
            Some("bytes 4-7/9"),
            Some("bytes 4-8/10"),
            Some("bytes 4-8/*"),
        ] {
            assert!(range_skip(206, 4, 9, bad, None).is_err());
        }
        assert!(range_skip(206, 4, 9, Some("bytes 4-8/9"), Some("9")).is_err());
        assert!(range_skip(200, 4, 9, Some("bytes 4-8/9"), Some("9")).is_err());
        assert!(range_skip(200, 4, 9, None, Some("5")).is_err());
        assert!(range_skip(200, 9, 9, None, None).is_err());
    }

    #[test]
    fn retries_only_transient_errors_and_resumes_without_repeating_a_prefix() -> Result<()> {
        for supports_range in [true, false] {
            let mut calls = vec![];
            let mut target = Vec::new();
            let mut stream = Resuming::new(9, &|| false, |offset| {
                calls.push(offset);
                match calls.len() {
                    1 => Err(ureq::Error::StatusCode(503)).context("temporary failure"),
                    2 => Ok(bytes(b"1234", 0)),
                    3 if supports_range => Ok(bytes(b"56789", 0)),
                    3 => Ok(bytes(b"123456789", 4)),
                    _ => panic!("unbounded retries"),
                }
            });
            stream.read_to_end(&mut target)?;
            assert_eq!(calls, vec![0, 0, 4]);
            assert_eq!(target, b"123456789");
        }
        let mut attempts = 0;
        let mut stream = Resuming::new(9, &|| false, |_| {
            attempts += 1;
            Err(ureq::Error::StatusCode(404)).context("permanent failure")
        });
        assert!(stream.read_to_end(&mut vec![]).is_err());
        assert_eq!(attempts, 1);
        Ok(())
    }

    #[test]
    fn stopping_during_backoff_prevents_a_second_request() {
        let cancelled = Cell::new(false);
        let cancel = || cancelled.get();
        let mut attempts = 0;
        let mut stream = Resuming::new(9, &cancel, |_| {
            attempts += 1;
            cancelled.set(true);
            Err(ureq::Error::ConnectionFailed).context("offline")
        });
        assert!(
            stream
                .read_to_end(&mut vec![])
                .unwrap_err()
                .to_string()
                .contains("取消")
        );
        assert_eq!(attempts, 1);
    }

    /// Intentionally cap the first real signed CDN body. The second request
    /// must deliver the correct suffix or a complete verified replacement.
    #[test]
    #[ignore = "requires an explicit online test against the pinned model source"]
    fn real_interrupted_https_body_resumes_with_exact_hash() -> Result<()> {
        let agent = client();
        let f = &model("chinese-ner")?.files[2];
        let mut offsets = vec![];
        let mut events = vec![];
        let mut reader = Resuming::new(f.size, &|| false, |offset| {
            let mut s = once(&agent, f, offset, &|| false)?;
            offsets.push((offset, s.skip));
            if offset == 0 {
                s.reader = Box::new(s.reader.take(1_100_000));
            }
            Ok(s)
        });
        transfer(
            f,
            &mut reader,
            &mut io::sink(),
            &mut |done| events.push(done),
            &|| false,
        )?;
        println!(
            "verified {} bytes, requests (offset, discarded): {offsets:?}, progress: {events:?}",
            f.size
        );
        assert_eq!(offsets[0].0, 0);
        assert_eq!(offsets[1].0, 1_100_000);
        assert!(events.windows(2).all(|w| w[0] < w[1]));
        assert_eq!(events.last(), Some(&f.size));
        Ok(())
    }

    #[test]
    #[ignore = "requires an explicit online test against the pinned model source"]
    fn real_online_install_verify_and_cancelled_reinstall() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let store = ModelStore::new(folder.path().join("models"));
        let m = model("chinese-ner")?;
        let mut events = vec![];
        let path = store.install(&m.id, None, &mut |e| events.push(e), &|| false)?;
        assert_eq!(events.last().unwrap().done, m.download_bytes());
        assert!(events.windows(2).all(|w| w[0].done <= w[1].done));
        assert!(
            events
                .iter()
                .all(|e| e.total == m.download_bytes() && e.done <= e.total)
        );
        let before = fs::read(path.join("textflow-model.json"))?;
        let stop = Cell::new(false);
        let mut cancelled_at = 0;
        let err = store
            .install(
                &m.id,
                None,
                &mut |e| {
                    if e.file == "model.onnx" && e.done > 1_048_576 {
                        cancelled_at = e.done;
                        stop.set(true)
                    }
                },
                &|| stop.get(),
            )
            .unwrap_err();
        assert!(format!("{err:#}").contains("取消"));
        assert_eq!(before, fs::read(path.join("textflow-model.json"))?);
        assert!(
            store
                .inventory()?
                .iter()
                .any(|i| i.id == m.id && i.state == State::Ready)
        );
        store.verify(&m.id, &mut |_| {}, &|| false)?;
        assert!(fs::read_dir(store.root())?.all(|e| {
            !e.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".textflow-stage-")
        }));
        println!(
            "installed {} bytes; cancelled at {cancelled_at}; old model hash verified; no partial files",
            m.download_bytes()
        );
        Ok(())
    }

    #[test]
    fn initial_and_redirected_hosts_are_constrained() {
        let origin = "huggingface.co";
        for model in crate::catalog() {
            for f in model.downloads() {
                // The converted files point to a source archive. The two
                // unmodified voices use pinned, direct Hugging Face URLs.
                if f.repository == "k2-fsa/sherpa-onnx" {
                    assert!(model.offline_only() && approved(&f.url(), origin).is_err());
                } else {
                    assert!(approved(&f.url(), origin).is_ok());
                }
            }
        }
        assert_eq!(
            approved("/api/resolve-cache/models/example", origin)
                .unwrap()
                .host(),
            Some(origin)
        );
        assert!(
            approved(
                "https://us.aws.cdn.hf.co/example?X-Amz-Signature=example",
                origin
            )
            .is_ok()
        );
        for location in [
            "http://huggingface.co/x",
            "//foreign.example/x",
            "https://foreign.example/",
            "https://huggingface.co:8080/x",
            "https://user@huggingface.co/x",
            "https://huggingface.co.foreign.example/x",
            "https://user@us.aws.cdn.hf.co/example",
            "https://127.0.0.1/test",
            "https://example.com\\@huggingface.co/test",
            "https://us.aws.cdn.hf.co.foreign.example/",
            "file:///w",
            "x",
            "/path#fragment",
        ] {
            assert!(approved(location, origin).is_err(), "{location}");
        }
    }
}
