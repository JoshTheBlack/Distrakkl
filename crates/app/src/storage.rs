//! Where files people upload are kept. Everything else is in the database.
//!
//! Two places are built in: a folder, and anything that speaks Amazon's S3. Adding another means
//! implementing `Files`.

use crate::error::{Fail, Res};
use aws_lc_rs::{digest, hmac};
use std::{future::Future, path::PathBuf, pin::Pin};
use url::Url;

type Work<'a, T> = Pin<Box<dyn Future<Output = Res<T>> + Send + 'a>>;

pub trait Files: Send + Sync {
    fn put<'a>(&'a self, name: &'a str, body: Vec<u8>) -> Work<'a, ()>;
    /// None when there is no such file.
    fn get<'a>(&'a self, name: &'a str) -> Work<'a, Option<Vec<u8>>>;
    /// Deleting a file that isn't there is fine.
    fn delete<'a>(&'a self, name: &'a str) -> Work<'a, ()>;
}

/// Names are made by the app, but this is the last chance to catch one that would leave the folder.
pub fn good_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 100
        && !name.starts_with('.')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'))
}

fn check(name: &str) -> Res<()> {
    if good_name(name) { Ok(()) } else { Err(Fail::missing("file")) }
}

fn trouble(e: impl ToString) -> Fail {
    Fail::new(500, "The file couldn't be read or saved.").detail(e)
}

pub struct Folder(pub PathBuf);

impl Files for Folder {
    fn put<'a>(&'a self, name: &'a str, body: Vec<u8>) -> Work<'a, ()> {
        Box::pin(async move {
            check(name)?;
            tokio::fs::create_dir_all(&self.0).await.map_err(trouble)?;
            // Written beside it and then renamed, so nobody ever reads half a file.
            let part = self.0.join(format!("{name}.part"));
            tokio::fs::write(&part, body).await.map_err(trouble)?;
            tokio::fs::rename(&part, self.0.join(name)).await.map_err(trouble)
        })
    }

    fn get<'a>(&'a self, name: &'a str) -> Work<'a, Option<Vec<u8>>> {
        Box::pin(async move {
            check(name)?;
            match tokio::fs::read(self.0.join(name)).await {
                Ok(b) => Ok(Some(b)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(trouble(e)),
            }
        })
    }

    fn delete<'a>(&'a self, name: &'a str) -> Work<'a, ()> {
        Box::pin(async move {
            check(name)?;
            match tokio::fs::remove_file(self.0.join(name)).await {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(trouble(e)),
                _ => Ok(()),
            }
        })
    }
}

/// Somebody else's files: they can be read and added to, but never deleted.
pub struct Kept<F>(pub F);

impl<F: Files> Files for Kept<F> {
    fn put<'a>(&'a self, name: &'a str, body: Vec<u8>) -> Work<'a, ()> {
        self.0.put(name, body)
    }

    fn get<'a>(&'a self, name: &'a str) -> Work<'a, Option<Vec<u8>>> {
        self.0.get(name)
    }

    fn delete<'a>(&'a self, _: &'a str) -> Work<'a, ()> {
        Box::pin(async { Ok(()) })
    }
}

/// S3 and the many services that copy it. Addresses are written as `server/bucket/file`, which all
/// of them accept.
pub struct S3 {
    /// The bucket's address, such as `https://s3.example.com/distrakkl`.
    pub bucket: Url,
    pub region: String,
    pub key: String,
    pub secret: String,
    pub http: reqwest::Client,
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

fn sha(b: &[u8]) -> String {
    hex(digest::digest(&digest::SHA256, b).as_ref())
}

impl S3 {
    /// The headers that prove a request is ours, following Amazon's fourth version of its rules.
    fn sign(&self, method: &str, path: &str, body: &[u8], at: jiff::Timestamp) -> [(&'static str, String); 3] {
        let stamp = at.strftime("%Y%m%dT%H%M%SZ").to_string();
        let day = &stamp[..8];
        let host = match self.bucket.port() {
            Some(p) => format!("{}:{p}", self.bucket.host_str().unwrap_or_default()),
            None => self.bucket.host_str().unwrap_or_default().into(),
        };
        let sum = sha(body);
        let signed = "host;x-amz-content-sha256;x-amz-date";
        let request = format!("{method}\n{path}\n\nhost:{host}\nx-amz-content-sha256:{sum}\nx-amz-date:{stamp}\n\n{signed}\n{sum}");
        let scope = format!("{day}/{}/s3/aws4_request", self.region);
        let text = format!("AWS4-HMAC-SHA256\n{stamp}\n{scope}\n{}", sha(request.as_bytes()));
        let step = |key: &[u8], data: &str| hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, key), data.as_bytes()).as_ref().to_vec();
        let key =
            [day, &self.region, "s3", "aws4_request"].iter().fold(format!("AWS4{}", self.secret).into_bytes(), |k, part| step(&k, part));
        let proof =
            format!("AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed}, Signature={}", self.key, hex(&step(&key, &text)));
        [("x-amz-content-sha256", sum), ("x-amz-date", stamp), ("authorization", proof)]
    }

    async fn send(&self, method: reqwest::Method, name: &str, body: Vec<u8>) -> Res<reqwest::Response> {
        check(name)?;
        let path = format!("{}/{name}", self.bucket.path().trim_end_matches('/'));
        let mut url = self.bucket.clone();
        url.set_path(&path);
        let mut r = self.http.request(method.clone(), url);
        for (k, v) in self.sign(method.as_str(), &path, &body, jiff::Timestamp::now()) {
            r = r.header(k, v);
        }
        r.body(body).send().await.map_err(|e| trouble(e.without_url()))
    }
}

async fn fine(r: reqwest::Response) -> Res<reqwest::Response> {
    if r.status().is_success() {
        return Ok(r);
    }
    let (status, why) = (r.status(), r.text().await.unwrap_or_default());
    Err(trouble(format!("the file service answered {status}: {}", why.chars().take(300).collect::<String>())))
}

impl Files for S3 {
    fn put<'a>(&'a self, name: &'a str, body: Vec<u8>) -> Work<'a, ()> {
        Box::pin(async move { fine(self.send(reqwest::Method::PUT, name, body).await?).await.map(drop) })
    }

    fn get<'a>(&'a self, name: &'a str) -> Work<'a, Option<Vec<u8>>> {
        Box::pin(async move {
            let r = self.send(reqwest::Method::GET, name, vec![]).await?;
            if r.status() == 404 {
                return Ok(None);
            }
            Ok(Some(fine(r).await?.bytes().await.map_err(trouble)?.to_vec()))
        })
    }

    fn delete<'a>(&'a self, name: &'a str) -> Work<'a, ()> {
        Box::pin(async move {
            let r = self.send(reqwest::Method::DELETE, name, vec![]).await?;
            if r.status() == 404 { Ok(()) } else { fine(r).await.map(drop) }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn works(f: &dyn Files) {
        assert!(f.get("a.webp").await.unwrap().is_none());
        f.put("a.webp", b"one".to_vec()).await.unwrap();
        f.put("a.webp", b"two".to_vec()).await.unwrap();
        assert_eq!(f.get("a.webp").await.unwrap().as_deref(), Some(&b"two"[..]));
        f.delete("a.webp").await.unwrap();
        f.delete("a.webp").await.unwrap();
        assert!(f.get("a.webp").await.unwrap().is_none());
        for bad in ["", "../x", "a/b", ".env", "a\\b"] {
            assert!(f.put(bad, vec![]).await.is_err(), "{bad}");
        }
    }

    #[tokio::test]
    async fn a_folder_keeps_files() {
        let dir = std::env::temp_dir().join(format!("distrakkl-files-{}", crate::ids::next()));
        works(&Folder(dir.clone())).await;
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Runs when TEST_S3 holds a bucket's address, such as http://minio:9000/test.
    #[tokio::test]
    async fn s3_keeps_files() {
        let Ok(url) = std::env::var("TEST_S3") else { return };
        let s3 = S3 {
            bucket: url.parse().unwrap(),
            region: "us-east-1".into(),
            key: "minioadmin".into(),
            secret: "minioadmin".into(),
            http: reqwest::Client::new(),
        };
        works(&s3).await;
    }
}
