//! Independent date evidence from exact verified resource bytes. Apple capture
//! remains authoritative, and legacy file times are never overwritten.
use super::{Catalog, CatalogError, Resource};
use crate::embedded_date::{valid_evidence, EmbeddedCaptureDate, EmbeddedDateSource};
use rusqlite::params;

pub(super) const SCHEMA_V10: &str = r#"
CREATE TABLE embedded_capture_dates(
  resource_id INTEGER PRIMARY KEY REFERENCES resources(id) ON DELETE CASCADE,
  asset_id INTEGER NOT NULL REFERENCES assets(id) ON DELETE CASCADE,
  source_sha TEXT NOT NULL CHECK(length(source_sha)=64),
  source_size INTEGER NOT NULL CHECK(source_size>0),
  local_iso TEXT NOT NULL CHECK(length(local_iso)=19),
  utc_offset_minutes INTEGER CHECK(utc_offset_minutes BETWEEN -840 AND 840),
  source TEXT NOT NULL CHECK(source IN ('exif_original','quicktime_creation')),
  CHECK(source!='quicktime_creation' OR utc_offset_minutes IS NOT NULL)
);
"#;

// Only visible original fallback assets are new candidates. Videos must
// already have a checked exact-SHA standalone Live classification; unknown
// or known motion resources are not swept or hashed by this operation.
impl Catalog {
    pub fn embedded_date_candidates(
        &self,
        after_id: i64,
        limit: usize,
    ) -> Result<Vec<Resource>, CatalogError> {
        let mut q=self.db.prepare("SELECT r.id,r.asset_id,r.kind,r.rel_path,r.size,r.sha256
          FROM resources r JOIN assets a ON a.id=r.asset_id
          LEFT JOIN embedded_capture_dates e ON e.resource_id=r.id AND e.asset_id=r.asset_id AND e.source_sha=r.sha256 AND e.source_size=r.size
          WHERE r.id>?1 AND r.kind='original' AND a.hidden=0 AND a.deleted_in_source=0 AND a.date_source IS NOT 'apple_capture'
            AND e.resource_id IS NULL AND (a.kind='photo' OR (a.kind='video' AND EXISTS(
                SELECT 1 FROM live_identity l WHERE l.resource_id=r.id AND l.source_sha=r.sha256 AND l.role IS NULL)))
            AND NOT EXISTS(SELECT 1 FROM resources l WHERE l.asset_id=r.asset_id AND l.kind='live_video')
            AND NOT EXISTS(SELECT 1 FROM live_identity l WHERE l.resource_id=r.id AND l.source_sha=r.sha256 AND l.role IS NOT NULL)
          ORDER BY r.id LIMIT ?2")?;
        let rows = q.query_map(params![after_id.max(0), limit.min(64) as i64], |r| {
            Ok(Resource {
                id: r.get(0)?,
                asset_id: r.get(1)?,
                kind: r.get(2)?,
                rel_path: r.get(3)?,
                size: r.get::<_, i64>(4)? as u64,
                sha256: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }
    /// Call only after byte identity/size/SHA verification from an exclusive
    /// verified stage or exact held ordinary original. Re-check the current
    /// catalog row transactionally. Never mutate the asset's original date.
    pub fn record_embedded_capture_date(
        &self,
        r: &Resource,
        value: &EmbeddedCaptureDate,
    ) -> Result<bool, CatalogError> {
        if !valid_evidence(value)
            || r.size == 0
            || r.size > i64::MAX as u64
            || r.sha256.len() != 64
            || !r.sha256.bytes().all(|c| c.is_ascii_hexdigit())
        {
            return Ok(false);
        }
        let source = match value.source {
            EmbeddedDateSource::ExifOriginal => "exif_original",
            EmbeddedDateSource::QuickTimeCreationDate => "quicktime_creation",
        };
        let changed=self.db.execute("INSERT INTO embedded_capture_dates(resource_id,asset_id,source_sha,source_size,local_iso,utc_offset_minutes,source)
          SELECT r.id,r.asset_id,r.sha256,r.size,?6,?7,?8 FROM resources r JOIN assets a ON a.id=r.asset_id
          WHERE r.id=?1 AND r.asset_id=?2 AND r.sha256=?3 AND r.size=?4 AND r.rel_path=?5
            AND r.kind='original' AND a.hidden=0 AND a.deleted_in_source=0 AND a.date_source IS NOT 'apple_capture'
            AND (a.kind='photo' OR (a.kind='video' AND EXISTS(
                SELECT 1 FROM live_identity l WHERE l.resource_id=r.id AND l.source_sha=r.sha256 AND l.role IS NULL)))
            AND NOT EXISTS(SELECT 1 FROM resources l WHERE l.asset_id=r.asset_id AND l.kind='live_video')
            AND NOT EXISTS(SELECT 1 FROM live_identity l WHERE l.resource_id=r.id AND l.source_sha=r.sha256 AND l.role IS NOT NULL)
          ON CONFLICT(resource_id) DO UPDATE SET asset_id=excluded.asset_id,source_sha=excluded.source_sha,source_size=excluded.source_size,
            local_iso=excluded.local_iso,utc_offset_minutes=excluded.utc_offset_minutes,source=excluded.source
          WHERE embedded_capture_dates.asset_id!=excluded.asset_id OR embedded_capture_dates.source_sha!=excluded.source_sha
            OR embedded_capture_dates.source_size!=excluded.source_size",
          params![r.id,r.asset_id,r.sha256,r.size as i64,r.rel_path,value.local_iso,value.utc_offset_minutes,source])?;
        Ok(changed == 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{DateSource, ImportMetadata, ResourceKind, SCHEMA_VERSION};
    fn setup() -> (tempfile::TempDir, Catalog) {
        let d = tempfile::tempdir().unwrap();
        let c = Catalog::open(&d.path().join("catalog.db")).unwrap();
        (d, c)
    }
    fn item(
        c: &Catalog,
        name: &str,
        sha: char,
        kind: &str,
        metadata: ImportMetadata<'_>,
    ) -> Resource {
        let hash = sha.to_string().repeat(64);
        c.register_verified_original(
            "folder",
            "synthetic",
            None,
            kind,
            &format!("imported/{name}"),
            25,
            &hash,
            metadata,
        )
        .unwrap();
        c.find_resource_by_hash(&hash).unwrap().unwrap()
    }
    fn date(local: &str, offset: Option<i32>) -> EmbeddedCaptureDate {
        EmbeddedCaptureDate {
            local_iso: local.into(),
            utc_offset_minutes: offset,
            source: EmbeddedDateSource::ExifOriginal,
        }
    }
    #[test]
    fn migration_and_precedence_no_original_date_mutation() {
        let (d, c) = setup();
        let r = item(
            &c,
            "a.jpg",
            'a',
            "photo",
            ImportMetadata::file_modified("2026-12-22T12:00:00Z"),
        );
        c.set_favorite(r.asset_id, true).unwrap();
        let album = c.create_album("Synthetic").unwrap();
        c.add_album_assets(album, &[r.asset_id]).unwrap();
        // A genuine V9 database has the same rows, but not the additive table.
        c.db.execute_batch("DROP TABLE cloud_capture_dates;DROP TABLE apple_person_face_crops;DROP TABLE embedded_capture_dates; PRAGMA user_version=9;")
            .unwrap();
        drop(c);
        let c = Catalog::open(&d.path().join("catalog.db")).unwrap();
        assert_eq!(
            c.db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            SCHEMA_VERSION
        );
        assert_eq!(c.embedded_date_candidates(0, 16).unwrap(), vec![r.clone()]);
        assert!(c
            .record_embedded_capture_date(&r, &date("2015-12-31T23:59:59", None))
            .unwrap());
        assert!(
            !c.record_embedded_capture_date(&r, &date("2018-01-01T00:00:00", Some(180)))
                .unwrap(),
            "same immutable source cannot overwrite"
        );
        let row = c.library().unwrap().remove(0);
        assert_eq!(row.taken_at_utc.as_deref(), Some("2026-12-22T12:00:00Z"));
        assert_eq!(row.date_source.as_deref(), Some("file_modified"));
        assert!(row.favorite);
        assert_eq!(
            row.embedded_original_local.as_deref(),
            Some("2015-12-31T23:59:59")
        );
        assert_eq!(row.embedded_original_offset_minutes, None);
        assert_eq!(
            c.search("a.jpg").unwrap()[0].embedded_original_local,
            row.embedded_original_local
        );
        assert_eq!(
            c.album_items(album).unwrap()[0].embedded_original_local,
            row.embedded_original_local
        );
        assert!(c.embedded_date_candidates(0, 16).unwrap().is_empty());
        c.db.execute("UPDATE assets SET date_source='apple_capture',taken_at_utc='2019-01-01T01:00:00Z',tz_offset_minutes=180 WHERE id=?1",[r.asset_id]).unwrap();
        let row = c.library().unwrap().remove(0);
        assert_eq!(row.date_source.as_deref(), Some("apple_capture"));
        assert_eq!(row.embedded_original_local, None);
        assert!(!c
            .record_embedded_capture_date(&r, &date("2021-01-01T00:00:00", Some(0)))
            .unwrap());
    }
    #[test]
    fn changed_resource_identity_and_live_excluded() {
        let (_d, c) = setup();
        let fallback = ImportMetadata::file_modified("2026-12-22T12:00:00Z");
        let r = item(&c, "a.jpg", 'a', "photo", fallback);
        let video = item(&c, "v.mov", 'b', "video", fallback);
        assert_eq!(c.embedded_date_candidates(0, 16).unwrap(), vec![r.clone()]);
        assert!(!c
            .record_embedded_capture_date(&video, &date("2017-02-03T04:05:06", Some(0)))
            .unwrap());
        c.record_live_identity(&video.sha256, None).unwrap();
        assert_eq!(c.embedded_date_candidates(0, 16).unwrap().len(), 2);
        let q = EmbeddedCaptureDate {
            local_iso: "2019-04-05T23:58:00".into(),
            utc_offset_minutes: Some(-330),
            source: EmbeddedDateSource::QuickTimeCreationDate,
        };
        assert!(c.record_embedded_capture_date(&video, &q).unwrap());
        assert_eq!(
            c.library()
                .unwrap()
                .iter()
                .find(|v| v.asset_id == video.asset_id)
                .unwrap()
                .embedded_original_offset_minutes,
            Some(-330)
        );
        let key = "c".repeat(64);
        c.record_live_identity(&video.sha256, Some(("motion", &key)))
            .unwrap();
        assert_eq!(
            c.library()
                .unwrap()
                .iter()
                .find(|v| v.asset_id == video.asset_id)
                .unwrap()
                .embedded_original_local,
            None
        );
        assert!(c
            .record_embedded_capture_date(&r, &date("2017-02-03T04:05:06", Some(0)))
            .unwrap());
        c.db.execute(
            "UPDATE resources SET sha256=?1 WHERE id=?2",
            params!["d".repeat(64), r.id],
        )
        .unwrap();
        assert_eq!(
            c.library()
                .unwrap()
                .iter()
                .find(|v| v.asset_id == r.asset_id)
                .unwrap()
                .embedded_original_local,
            None
        );
        assert!(!c
            .record_embedded_capture_date(&r, &date("2017-02-03T04:05:06", Some(0)))
            .unwrap());
        let replacement = c.find_resource_by_hash(&"d".repeat(64)).unwrap().unwrap();
        assert!(c
            .record_embedded_capture_date(&replacement, &date("2018-02-03T04:05:06", Some(0)))
            .unwrap());
        c.record_resource(
            replacement.asset_id,
            ResourceKind::LiveVideo,
            "imported/v2.mov",
            25,
            &"e".repeat(64),
        )
        .unwrap();
        assert_eq!(
            c.library()
                .unwrap()
                .iter()
                .find(|v| v.asset_id == r.asset_id)
                .unwrap()
                .embedded_original_local,
            None
        );
    }
    #[test]
    fn existing_apple_capture_hidden_and_invalid_evidence_not_candidates() {
        let (_d, c) = setup();
        let a = item(
            &c,
            "apple.jpg",
            'a',
            "photo",
            ImportMetadata {
                taken_at_utc: Some("2016-12-30T23:59:59Z"),
                date_source: Some(DateSource::AppleCapture),
                tz_offset_minutes: Some(180),
                favorite: None,
            },
        );
        let h = item(
            &c,
            "hidden.jpg",
            'b',
            "photo",
            ImportMetadata::file_modified("2026-12-22T12:00:00Z"),
        );
        c.set_hidden(h.asset_id, true).unwrap();
        let f = item(
            &c,
            "fallback.jpg",
            'c',
            "photo",
            ImportMetadata::file_modified("2026-12-22T12:00:00Z"),
        );
        assert_eq!(c.embedded_date_candidates(0, 16).unwrap(), vec![f.clone()]);
        for r in [a, h] {
            assert!(!c
                .record_embedded_capture_date(&r, &date("2015-12-31T23:59:59", None))
                .unwrap());
        }
        assert!(!c
            .record_embedded_capture_date(&f, &date("2015-02-31T23:59:59", None))
            .unwrap());
        assert!(!c
            .record_embedded_capture_date(&f, &date("2015-12-31T23:59:59", Some(841)))
            .unwrap());
    }
}
