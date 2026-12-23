//! Catalog-only recovery after the SQLite index was lost. The app supplies
//! hashes of original files verified inside a user-selected archive. This
//! code never creates/copies/removes media and never updates existing rows.
use super::{Catalog, CatalogError};
use rusqlite::params;
use std::collections::{BTreeMap, BTreeSet};
#[derive(Debug, Clone)]
pub struct RecoveredOriginal {
    pub rel_path: String,
    pub size: u64,
    pub sha256: String,
    pub is_video: bool,
}
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RecoveryCounts {
    pub indexed: usize,
    pub already_indexed: usize,
    pub duplicates: usize,
    pub conflicts: usize,
}
fn key(rel: &str) -> String {
    rel.replace('\\', "/").to_lowercase()
}
fn valid(original: &RecoveredOriginal) -> bool {
    let parts: Vec<_> = original.rel_path.split('/').collect();
    parts.len() >= 2
        && parts[0] == "imported"
        && parts.iter().all(|p| {
            !p.is_empty()
                && *p != "."
                && *p != ".."
                && !p.contains(['\\', ':'])
                && !p.ends_with(['.', ' '])
                && !p.eq_ignore_ascii_case(".ifoto")
                && !p.eq_ignore_ascii_case(".ifoto-staging")
                && !p.chars().any(char::is_control)
        })
        && original.size > 0
        && original.size <= i64::MAX as u64
        && original.sha256.len() == 64
        && original
            .sha256
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
impl Catalog {
    /// Rebuild only absent index entries. Preserve existing asset ids, tags,
    /// hidden/favorite flags, albums and paths. Duplicate physical bytes stay
    /// on disk; schema's one-resource-per-hash rule means just one catalog item.
    /// Unknown captured date and timezone stay NULL; no Apple/Live metadata
    /// is inferred. Returns conflict counts rather than repairing old records.
    pub fn recover_originals(
        &mut self,
        originals: &[RecoveredOriginal],
    ) -> Result<RecoveryCounts, CatalogError> {
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let mut paths = BTreeMap::<String, BTreeSet<(String, u64)>>::new();
        let mut hashes = BTreeSet::<String>::new();
        {
            let mut stmt = tx.prepare("SELECT rel_path,sha256,size FROM resources")?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })?;
            for row in rows {
                let (path, sha, size) = row?;
                let sha = sha.to_ascii_lowercase();
                paths
                    .entry(key(&path))
                    .or_default()
                    .insert((sha.clone(), size as u64));
                hashes.insert(sha);
            }
        }
        let mut counts = RecoveryCounts::default();
        let mut device = None;
        for original in originals {
            if !valid(original) {
                counts.conflicts += 1;
                continue;
            }
            let path = key(&original.rel_path);
            // If a path already belongs to a different row/hash, never
            // claim restoration or silently replace existing bytes/metadata.
            if let Some(previous) = paths.get(&path) {
                if previous.len() == 1
                    && previous.contains(&(original.sha256.clone(), original.size))
                {
                    counts.already_indexed += 1;
                } else {
                    counts.conflicts += 1;
                }
                continue;
            }
            if hashes.contains(&original.sha256) {
                counts.duplicates += 1;
                continue;
            }
            let device_id = if let Some(id) = device {
                id
            } else {
                tx.execute("INSERT OR IGNORE INTO devices (source,source_device_id) VALUES ('recovered_archive','local-originals')",[])?;
                let id=tx.query_row("SELECT id FROM devices WHERE source='recovered_archive' AND source_device_id='local-originals'",[],|r|r.get::<_,i64>(0))?;
                device = Some(id);
                id
            };
            let uuid = format!("recovered-sha256-{}", original.sha256);
            // Existing orphan asset with same recovery UUID is preserved too;
            // do not co-opt a row that lacks the exact resource evidence.
            let changed = tx.execute(
                "INSERT OR IGNORE INTO assets (device_id,asset_uuid,kind) VALUES (?1,?2,?3)",
                params![
                    device_id,
                    uuid,
                    if original.is_video { "video" } else { "photo" }
                ],
            )?;
            if changed != 1 {
                counts.conflicts += 1;
                continue;
            }
            let asset_id = tx.last_insert_rowid();
            tx.execute("INSERT INTO resources (asset_id,kind,rel_path,size,sha256) VALUES (?1,'original',?2,?3,?4)",
                params![asset_id,original.rel_path,original.size as i64,original.sha256])?;
            hashes.insert(original.sha256.clone());
            paths
                .entry(path)
                .or_default()
                .insert((original.sha256.clone(), original.size));
            counts.indexed += 1;
        }
        tx.commit()?;
        Ok(counts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::ResourceKind;
    fn row(path: &str, c: char) -> RecoveredOriginal {
        RecoveredOriginal {
            rel_path: path.into(),
            size: 5,
            sha256: c.to_string().repeat(64),
            is_video: false,
        }
    }
    #[test]
    fn recovery_idempotent_duplicate_preserved_and_unknown_metadata() {
        let d = tempfile::tempdir().unwrap();
        let mut c = Catalog::open(&d.path().join("catalog.db")).unwrap();
        let a = row("imported/old/one.jpg", 'a');
        let b = row("imported/old/duplicate.jpg", 'a');
        let items = vec![a, b];
        assert_eq!(
            c.recover_originals(&items).unwrap(),
            RecoveryCounts {
                indexed: 1,
                duplicates: 1,
                ..Default::default()
            }
        );
        let old = c.library().unwrap();
        assert_eq!(old.len(), 1);
        assert!(old[0].taken_at_utc.is_none());
        assert!(old[0].asset_uuid.starts_with("recovered-sha256-"));
        assert_eq!(
            c.recover_originals(&items).unwrap(),
            RecoveryCounts {
                already_indexed: 1,
                duplicates: 1,
                ..Default::default()
            }
        );
        assert_eq!(c.library().unwrap(), old);
    }
    #[test]
    fn conflicts_never_change_original_existing_asset_and_metadata() {
        let d = tempfile::tempdir().unwrap();
        let mut c = Catalog::open(&d.path().join("catalog.db")).unwrap();
        let device = c.device("apple_usb", "synthetic", None).unwrap();
        let id = c
            .upsert_asset(
                device,
                "asset",
                "photo",
                Some("2020-01-01T00:00:00Z"),
                Some(180),
                true,
                true,
                false,
            )
            .unwrap();
        let original = row("imported/old/one.jpg", 'a');
        c.record_resource(
            id,
            ResourceKind::Original,
            &original.rel_path,
            original.size,
            &original.sha256,
        )
        .unwrap();
        let old = c.library().unwrap();
        let same = row("imported/old/one.jpg", 'a');
        let conflict = row("imported/old/ONE.JPG", 'b');
        let added = row("imported/old/two.jpg", 'c');
        assert_eq!(
            c.recover_originals(&[same, conflict, added]).unwrap(),
            RecoveryCounts {
                indexed: 1,
                already_indexed: 1,
                conflicts: 1,
                ..Default::default()
            }
        );
        let now = c.library().unwrap();
        assert_eq!(now[0], old[0]);
        assert_eq!(now.len(), 2);
        assert!(now[1].taken_at_utc.is_none());
    }
    #[test]
    fn invalid_paths_do_not_write_entries() {
        let d = tempfile::tempdir().unwrap();
        let mut c = Catalog::open(&d.path().join("catalog.db")).unwrap();
        let items = [
            row("../outside.jpg", 'a'),
            row("imported/.ifoto/x.jpg", 'a'),
            row("imported/x.jpg:ads", 'a'),
            row("imported/../x.jpg", 'a'),
        ];
        assert_eq!(c.recover_originals(&items).unwrap().conflicts, 4);
        assert!(c.library().unwrap().is_empty());
    }
}
