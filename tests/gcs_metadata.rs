use ruhtsjdk::htsjdk::{
    io::{GcsFileAttributes, HtsPath},
    samtools::util::{HttpError, HttpMethod, HttpRequest, HttpResponse, HttpTransport},
};
use std::sync::Mutex;

struct Storage(Mutex<Vec<String>>);
impl HttpTransport for Storage {
    fn execute(&self, req: HttpRequest<'_>) -> Result<HttpResponse, HttpError> {
        assert_eq!(req.method, HttpMethod::Get);
        let suffix = req
            .url
            .strip_prefix("https://storage.googleapis.com/storage/v1/b/demo-bucket/o")
            .unwrap();
        self.0.lock().unwrap().push(suffix.to_string());
        let (status, body) = match suffix {
            "/a%2Fb%20c%23d?projection=full" => (200, r#"{"size":"0"}"#),
            "/private?projection=full" => (403, r#"{"error":{"message":"access denied"}}"#),
            "?maxResults=1&prefix=dir/&projection=full" => {
                (200, r#"{"items":[{"name":"dir/member"}]}"#)
            }
            "?maxResults=1&prefix=missing/&projection=full" => (200, "{}"),
            _ => (404, "{}"),
        };
        Ok(HttpResponse::new(status, "", Vec::new(), body.as_bytes()))
    }
}

#[test]
fn distinguish_objects_and_directories_without_reading_object_data() {
    let storage = Storage(Mutex::default());
    for key in ["", "/", "/.", "/path/.."] {
        assert_eq!(
            HtsPath::readGcsAttributes("demo-bucket", key, &storage).unwrap(),
            GcsFileAttributes::Directory
        );
    }
    assert!(storage.0.lock().unwrap().is_empty());
    for (key, expected) in [
        ("/a/b c#d", GcsFileAttributes::Object),
        ("/dir", GcsFileAttributes::Directory),
        ("/other/", GcsFileAttributes::Directory),
    ] {
        let got = HtsPath::readGcsAttributes("demo-bucket", key, &storage).unwrap();
        assert_eq!(got, expected);
        assert!(!got.isOther());
    }
    assert_eq!(storage.0.lock().unwrap().len(), 4);
}

#[test]
fn preserve_a_missing_path_and_do_not_retry_permission_failures_as_directories() {
    let storage = Storage(Mutex::default());
    let err = HtsPath::readGcsAttributes("demo-bucket", "/missing", &storage).unwrap_err();
    assert_eq!(err.className(), "java.nio.file.NoSuchFileException");
    assert_eq!(err.getMessage(), "gs://demo-bucket/missing");
    let err = HtsPath::readGcsAttributes("demo-bucket", "/private", &storage).unwrap_err();
    assert_eq!(err.className(), "com.google.cloud.storage.StorageException");
    assert_eq!(err.getMessage(), "access denied");
    assert_eq!(storage.0.lock().unwrap().len(), 3);
}
