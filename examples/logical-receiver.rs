//! Native artifact receiver. Transport and trust admission remain owner actions.
use std::fs::{File, OpenOptions};
use std::io::{BufReader, Read};
use std::os::unix::fs::OpenOptionsExt;

use quipu::applier::Applier;
use quipu::store_replica::{FullStoreManifest, SnapshotTrust};
use quipu::{Error, Result, Store};

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Admission {
    public_key_hex: String,
    source: quipu::replica_manifest::Source,
    journal_generation: String,
    catalog_digest: String,
    manifest_sha256: String,
}

fn file(path: &str) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| Error::InvalidValue("input file unavailable".into()))?;
    if !file
        .metadata()
        .map_err(|_| Error::InvalidValue("input metadata unavailable".into()))?
        .is_file()
    {
        return Err(Error::InvalidValue("input must be a regular file".into()));
    }
    Ok(file)
}

fn json<T: serde::de::DeserializeOwned>(path: &str) -> Result<T> {
    let mut bytes = Vec::new();
    file(path)?
        .take(1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::InvalidValue("input read failed".into()))?;
    if bytes.len() > 1024 * 1024 {
        return Err(Error::InvalidValue("descriptor exceeds byte cap".into()));
    }
    serde_json::from_slice(&bytes)
        .map_err(|_| Error::InvalidValue("invalid input descriptor".into()))
}

fn run(args: &[String]) -> Result<()> {
    // Explicit destination, with no configuration/default database fallback.
    let [_, mode, destination, admission, input, rest @ ..] = args else {
        return Err(Error::InvalidValue("usage: logical-receiver bootstrap DB ADMISSION SPOOL MANIFEST SIGNATURE_JSON MAX_BYTES | tail DB ADMISSION REVISIONS_JSONL".into()));
    };
    if !matches!(mode.as_str(), "bootstrap" | "tail")
        || (mode == "bootstrap" && rest.len() != 3)
        || (mode == "tail" && !rest.is_empty())
    {
        return Err(Error::InvalidValue(
            "invalid receiver mode/arguments".into(),
        ));
    }
    let admission: Admission = json(admission)?;
    let input = file(input)?;
    let _lock = quipu::writer_lock::WriterLock::acquire(destination)?;
    let mut store = Store::open(destination)?;
    let mut applier = Applier::open(&store)?;
    applier.require_logical_store(SnapshotTrust {
        public_key_hex: admission.public_key_hex,
        source: admission.source,
        journal_generation: admission.journal_generation,
        catalog_digest: admission.catalog_digest,
        manifest_sha256: admission.manifest_sha256,
    })?;
    if mode == "bootstrap" {
        let manifest: FullStoreManifest = json(&rest[0])?;
        let signature: String = json(&rest[1])?;
        let ceiling: u64 = rest[2]
            .parse()
            .map_err(|_| Error::InvalidValue("invalid byte ceiling".into()))?;
        quipu::logical_io::bootstrap(
            &mut applier,
            &mut store,
            &manifest,
            &signature,
            BufReader::new(input),
            ceiling,
        )?;
    } else {
        // Reopen only an already bootstrapped logical store; never create a
        // new fact-only cursor by treating a revision as an initial snapshot.
        if applier.logical_revision().is_none() {
            return Err(Error::InvalidValue(
                "logical bootstrap required before tail".into(),
            ));
        }
        let mut reader = BufReader::new(input);
        while quipu::logical_io::revision(&mut applier, &mut store, &mut reader)?.is_some() {}
    }
    println!(
        "{}",
        serde_json::json!({"logical_revision":applier.logical_revision(), "ready":false})
    );
    Ok(())
}

fn main() {
    if let Err(error) = run(&std::env::args().collect::<Vec<_>>()) {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use quipu::store_replica::{manifest_hash, sign_snapshot};

    #[test]
    fn actual_receiver_bootstraps_signed_private_artifacts_and_resumes() {
        let dir = tempfile::tempdir().unwrap();
        let source = Store::open_in_memory().unwrap();
        source.graph_create("urn:fixture:retained").unwrap();
        quipu::store_stream::initialize(&source).unwrap();
        let mut spool = Vec::new();
        let receipt =
            quipu::store_stream::write_snapshot(&source, &mut spool, 4 * 1024 * 1024).unwrap();
        let manifest =
            FullStoreManifest::new(receipt.header, receipt.sha256, receipt.rows, receipt.bytes);
        let key =
            quipu::signing::SigningIdentity::load(&dir.path().join("key"), "fixture").unwrap();
        let admission = serde_json::json!({
            "public_key_hex":key.public_key_hex(),"source":manifest.header.source,
            "journal_generation":manifest.header.journal.generation,
            "catalog_digest":manifest.header.journal.catalog_digest,
            "manifest_sha256":manifest_hash(&manifest).unwrap(),
        });
        for (name, value) in [
            ("admission", admission),
            ("manifest", serde_json::to_value(&manifest).unwrap()),
            (
                "signature",
                serde_json::json!(sign_snapshot(&manifest, &key).unwrap()),
            ),
        ] {
            std::fs::write(dir.path().join(name), serde_json::to_vec(&value).unwrap()).unwrap();
        }
        std::fs::write(dir.path().join("spool"), &spool).unwrap();
        let path = |name: &str| dir.path().join(name).to_string_lossy().into_owned();
        run(&[
            "receiver".into(),
            "bootstrap".into(),
            path("replica.db"),
            path("admission"),
            path("spool"),
            path("manifest"),
            path("signature"),
            manifest.bytes.to_string(),
        ])
        .unwrap();
        std::fs::write(dir.path().join("revisions"), b"").unwrap();
        run(&[
            "receiver".into(),
            "tail".into(),
            path("replica.db"),
            path("admission"),
            path("revisions"),
        ])
        .unwrap();
        let reader = Store::open_read_only(&path("replica.db")).unwrap();
        assert!(
            reader
                .registered_graph_id("urn:fixture:retained")
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn inputs_refuse_links_directories_oversize_json_and_bad_cli() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("original");
        std::fs::write(&original, b"{}").unwrap();
        let link = dir.path().join("link");
        symlink(&original, &link).unwrap();
        assert!(file(link.to_str().unwrap()).is_err());
        assert!(file(dir.path().to_str().unwrap()).is_err());
        std::fs::write(&original, vec![b' '; 1024 * 1024 + 1]).unwrap();
        assert!(json::<serde_json::Value>(original.to_str().unwrap()).is_err());
        assert!(run(&["receiver".into()]).is_err());
    }
}
