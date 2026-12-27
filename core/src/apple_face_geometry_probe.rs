//! Aggregate-only key-face geometry diagnostic. This is deliberately NOT a
//! coordinate transform or source image crop. iOS axis/size/adjustment basis
//! is not proven by the current public schema evidence.
use super::{columns, includes, valid_uuid};
use rusqlite::Connection;
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Instant,
};

pub(super) fn report(
    db: &Connection,
    groups: &BTreeMap<&str, u64>,
    deadline: Instant,
) -> Option<BTreeMap<String, u64>> {
    if groups.len() > 20_000 || Instant::now() >= deadline {
        return None;
    }
    let face = columns(db, "ZDETECTEDFACE").ok()??;
    let person = columns(db, "ZPERSON").ok()??;
    let asset = columns(db, "ZASSET").ok()??;
    if !includes(
        &person,
        &[
            "ZPERSONUUID",
            "ZKEYFACE",
            "ZCLOUDDELETESTATE",
            "ZMERGETARGETPERSON",
        ],
    ) || !includes(&face, &["ZHIDDEN", "ZISINTRASH", "ZASSETVISIBLE"])
        || !includes(
            &asset,
            &["ZHIDDEN", "ZTRASHEDSTATE", "ZVISIBILITYSTATE", "ZKIND"],
        )
    {
        return None;
    }
    let old = includes(&face, &["ZASSET", "ZPERSON"]);
    let modern = includes(&face, &["ZASSETFORFACE", "ZPERSONFORFACE"]);
    let (afk, pfk) = match (old, modern) {
        (true, false) if !face.contains("ZASSETFORFACE") && !face.contains("ZPERSONFORFACE") => {
            ("ZASSET", "ZPERSON")
        }
        (false, true) if !face.contains("ZASSET") && !face.contains("ZPERSON") => {
            ("ZASSETFORFACE", "ZPERSONFORFACE")
        }
        _ => return None,
    };
    // Raw values are never selected into the result. Only fixed category
    // strings from SQL, with group UUID used privately for intersection.
    let key=format!("CASE WHEN typeof(p.ZKEYFACE)!='integer' OR p.ZKEYFACE<=0 THEN 'missing_key'
       WHEN k.Z_PK IS NULL THEN 'missing_face'
       WHEN typeof(k.{pfk})!='integer' OR k.{pfk}!=p.Z_PK THEN 'wrong_person'
       WHEN k.ZHIDDEN IS NOT 0 OR k.ZISINTRASH IS NOT 0 OR k.ZASSETVISIBLE IS NOT 1 THEN 'face_unavailable'
       WHEN a.Z_PK IS NULL OR typeof(k.{afk})!='integer' THEN 'missing_asset'
       WHEN a.ZHIDDEN IS NOT 0 OR a.ZTRASHEDSTATE IS NOT 0 OR a.ZVISIBILITYSTATE IS NOT 0 THEN 'asset_unavailable'
       WHEN a.ZKIND IS NOT 0 THEN 'not_still'
       ELSE 'exact_visible_still' END");
    let xy = if includes(&face, &["ZCENTERX", "ZCENTERY"]) {
        "CASE WHEN k.ZCENTERX IS NULL OR k.ZCENTERY IS NULL THEN 'null'
          WHEN typeof(k.ZCENTERX) IN ('integer','real') AND typeof(k.ZCENTERY) IN ('integer','real')
          AND k.ZCENTERX BETWEEN 0 AND 1 AND k.ZCENTERY BETWEEN 0 AND 1 THEN 'unit_range'
          ELSE 'invalid_or_outside_unit_range' END"
    } else {
        "'absent_schema'"
    };
    let size = if face.contains("ZSIZE") {
        "CASE WHEN k.ZSIZE IS NULL THEN 'null' WHEN typeof(k.ZSIZE) IN ('integer','real') AND k.ZSIZE>0 AND k.ZSIZE<=1 THEN 'positive_unit_range' ELSE 'invalid_or_outside_unit_range' END"
    } else {
        "'absent_schema'"
    };
    let dims = if includes(&face, &["ZSOURCEWIDTH", "ZSOURCEHEIGHT"])
        && includes(&asset, &["ZWIDTH", "ZHEIGHT"])
    {
        "CASE WHEN k.ZSOURCEWIDTH IS NULL OR k.ZSOURCEHEIGHT IS NULL OR a.ZWIDTH IS NULL OR a.ZHEIGHT IS NULL THEN 'null'
          WHEN typeof(k.ZSOURCEWIDTH)!='integer' OR typeof(k.ZSOURCEHEIGHT)!='integer' OR typeof(a.ZWIDTH)!='integer' OR typeof(a.ZHEIGHT)!='integer'
            OR k.ZSOURCEWIDTH NOT BETWEEN 1 AND 100000 OR k.ZSOURCEHEIGHT NOT BETWEEN 1 AND 100000 OR a.ZWIDTH NOT BETWEEN 1 AND 100000 OR a.ZHEIGHT NOT BETWEEN 1 AND 100000 THEN 'invalid'
          WHEN k.ZSOURCEWIDTH=a.ZWIDTH AND k.ZSOURCEHEIGHT=a.ZHEIGHT THEN 'same_dimensions'
          WHEN k.ZSOURCEWIDTH=a.ZHEIGHT AND k.ZSOURCEHEIGHT=a.ZWIDTH THEN 'swapped_dimensions'
          WHEN k.ZSOURCEWIDTH*a.ZHEIGHT=k.ZSOURCEHEIGHT*a.ZWIDTH THEN 'same_ratio'
          WHEN k.ZSOURCEWIDTH*a.ZWIDTH=k.ZSOURCEHEIGHT*a.ZHEIGHT THEN 'swapped_ratio'
          ELSE 'different_ratio' END"
    } else {
        "'absent_schema'"
    };
    let orientation = if asset.contains("ZORIENTATION") {
        "CASE WHEN a.ZORIENTATION IS NULL THEN 'null' WHEN typeof(a.ZORIENTATION)!='integer' THEN 'invalid'
          WHEN a.ZORIENTATION=1 THEN 'value_1' WHEN a.ZORIENTATION BETWEEN 2 AND 4 THEN 'value_2_4'
          WHEN a.ZORIENTATION BETWEEN 5 AND 8 THEN 'value_5_8' ELSE 'unknown' END"
    } else {
        "'absent_schema'"
    };
    // Equal version fields do NOT prove the pixels are the unedited original.
    let adjustment = if face.contains("ZADJUSTMENTVERSION")
        && asset.contains("ZFACEADJUSTMENTVERSION")
    {
        "CASE WHEN k.ZADJUSTMENTVERSION IS NULL AND a.ZFACEADJUSTMENTVERSION IS NULL THEN 'both_null'
          WHEN k.ZADJUSTMENTVERSION IS NULL OR a.ZFACEADJUSTMENTVERSION IS NULL THEN 'one_null'
          WHEN typeof(k.ZADJUSTMENTVERSION) NOT IN ('integer','real') OR typeof(a.ZFACEADJUSTMENTVERSION) NOT IN ('integer','real') THEN 'unknown_type'
          WHEN k.ZADJUSTMENTVERSION=a.ZFACEADJUSTMENTVERSION THEN 'equal_nonnull' ELSE 'different' END"
    } else {
        "'absent_schema'"
    };
    let local_hint = if includes(&asset, &["ZDIRECTORY", "ZFILENAME"]) {
        "CASE WHEN typeof(a.ZDIRECTORY)='text' AND typeof(a.ZFILENAME)='text' AND a.ZDIRECTORY GLOB 'DCIM/*APPLE' AND length(a.ZFILENAME)>0 THEN 'dcim_path_hint' ELSE 'no_dcim_hint' END"
    } else {
        "'absent_schema'"
    };
    // Diagnose zero exact Apple crop availability without reading any JPEG,
    // faceprint, contact blob or full metadata value. length(blob) only.
    let crop_cols = columns(db, "ZFACECROP").ok().flatten();
    let crop_ok = face.contains("ZFACECROP")
        && crop_cols.as_ref().is_some_and(|c| {
            includes(
                c,
                &[
                    "ZFACE",
                    "ZPERSON",
                    "ZASSET",
                    "ZSTATE",
                    "ZTYPE",
                    "ZCLOUDDELETESTATE",
                    "ZRESOURCEDATA",
                ],
            )
        });
    let crop_join = if crop_ok {
        "LEFT JOIN ZFACECROP c ON c.Z_PK=k.ZFACECROP"
    } else {
        ""
    };
    let crop = if crop_ok {
        "CASE WHEN typeof(k.ZFACECROP)!='integer' OR k.ZFACECROP<=0 THEN 'missing_link'
          WHEN c.Z_PK IS NULL THEN 'missing_row'
          WHEN c.ZFACE IS NOT k.Z_PK OR c.ZPERSON IS NOT p.Z_PK OR c.ZASSET IS NOT a.Z_PK THEN 'reciprocal_mismatch'
          WHEN c.ZCLOUDDELETESTATE IS NOT 0 THEN 'cloud_state'
          WHEN c.ZSTATE IS NOT 5 THEN 'not_validated_state'
          WHEN c.ZTYPE IS NOT 1 THEN 'not_active_type'
          WHEN typeof(c.ZRESOURCEDATA)!='blob' THEN 'missing_blob'
          WHEN length(c.ZRESOURCEDATA) NOT BETWEEN 32 AND 131072 THEN 'blob_outside_bound'
          ELSE 'blob_shape_candidate_only' END"
    } else {
        "'absent_schema'"
    };
    let sql=format!("SELECT p.ZPERSONUUID,{key},{xy},{size},{dims},{orientation},{adjustment},{local_hint},{crop}
      FROM ZPERSON p LEFT JOIN ZDETECTEDFACE k ON k.Z_PK=p.ZKEYFACE
      LEFT JOIN ZASSET a ON a.Z_PK=k.{afk} {crop_join}
      WHERE p.ZCLOUDDELETESTATE=0 AND (p.ZMERGETARGETPERSON IS NULL OR p.ZMERGETARGETPERSON=0)
      LIMIT 500001");
    let mut stmt = db.prepare(&sql).ok()?;
    let mut rows = stmt.query([]).ok()?;
    let mut seen = BTreeSet::new();
    let mut count = 0usize;
    let mut out = BTreeMap::new();
    let mut add = |k: String| *out.entry(k).or_insert(0u64) += 1;
    while let Some(row) = rows.next().ok()? {
        count += 1;
        if count > 500_000 || Instant::now() >= deadline {
            return None;
        }
        let Some(uuid) = row
            .get::<_, Option<String>>(0)
            .ok()?
            .filter(|v| valid_uuid(v))
            .map(|u| u.to_ascii_lowercase())
        else {
            continue;
        };
        if !groups.contains_key(uuid.as_str()) {
            continue;
        }
        if !seen.insert(uuid) {
            return None;
        }
        let key = row.get::<_, String>(1).ok()?;
        add(format!("people.face_geometry.key.{key}"));
        if key != "exact_visible_still" {
            continue;
        }
        for (i, label) in [
            "xy",
            "size",
            "dimensions",
            "orientation",
            "adjustment",
            "asset_hint",
            "direct_crop",
        ]
        .into_iter()
        .enumerate()
        {
            let bucket = row.get::<_, String>(i + 2).ok()?;
            add(format!("people.face_geometry.{label}.{bucket}"));
        }
    }
    out.insert(
        "people.face_geometry.candidate_groups".into(),
        groups.len() as u64,
    );
    out.insert(
        "people.face_geometry.examined_groups".into(),
        seen.len() as u64,
    );
    out.insert("people.face_geometry.render_basis_proven".into(), 0);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    fn db() -> Connection {
        let d = Connection::open_in_memory().unwrap();
        d.execute_batch("CREATE TABLE ZPERSON(Z_PK INTEGER PRIMARY KEY,ZPERSONUUID TEXT,ZKEYFACE INTEGER,ZCLOUDDELETESTATE INTEGER,ZMERGETARGETPERSON INTEGER);
   CREATE TABLE ZDETECTEDFACE(Z_PK INTEGER PRIMARY KEY,ZASSETFORFACE INTEGER,ZPERSONFORFACE INTEGER,ZHIDDEN INTEGER,ZISINTRASH INTEGER,ZASSETVISIBLE INTEGER,ZCENTERX REAL,ZCENTERY REAL,ZSIZE REAL,ZSOURCEWIDTH INTEGER,ZSOURCEHEIGHT INTEGER,ZADJUSTMENTVERSION REAL,ZFACECROP INTEGER);
   CREATE TABLE ZASSET(Z_PK INTEGER PRIMARY KEY,ZHIDDEN INTEGER,ZTRASHEDSTATE INTEGER,ZVISIBILITYSTATE INTEGER,ZKIND INTEGER,ZWIDTH INTEGER,ZHEIGHT INTEGER,ZORIENTATION INTEGER,ZFACEADJUSTMENTVERSION REAL,ZDIRECTORY TEXT,ZFILENAME TEXT);
   CREATE TABLE ZFACECROP(Z_PK INTEGER PRIMARY KEY,ZFACE INTEGER,ZPERSON INTEGER,ZASSET INTEGER,ZSTATE INTEGER,ZTYPE INTEGER,ZCLOUDDELETESTATE INTEGER,ZRESOURCEDATA BLOB);
   INSERT INTO ZPERSON VALUES(1,'11111111-1111-1111-1111-111111111111',10,0,NULL),(2,'22222222-2222-2222-2222-222222222222',20,0,NULL),(3,'33333333-3333-3333-3333-333333333333',10,0,NULL),(4,'44444444-4444-4444-4444-444444444444',40,0,NULL);
   INSERT INTO ZASSET VALUES(100,0,0,0,0,4000,3000,1,NULL,'DCIM/100APPLE','synthetic.jpg'),(200,0,0,0,0,3000,4000,6,5.0,'DCIM/100APPLE','synthetic2.jpg'),(400,0,0,0,0,2000,3000,2,9.0,NULL,NULL);
   INSERT INTO ZDETECTEDFACE VALUES(10,100,1,0,0,1,0.2,0.8,0.15,4000,3000,NULL,1),(20,200,2,0,0,1,0.9,0.1,0.2,4000,3000,5.0,NULL),(40,400,4,0,0,1,1.1,-2,-1,100,101,8.0,4);
   INSERT INTO ZFACECROP VALUES(1,10,1,100,5,1,0,zeroblob(100)),(4,40,1,400,5,1,0,zeroblob(100));").unwrap();
        d
    }
    fn groups() -> BTreeMap<&'static str, u64> {
        [
            "11111111-1111-1111-1111-111111111111",
            "22222222-2222-2222-2222-222222222222",
            "33333333-3333-3333-3333-333333333333",
            "44444444-4444-4444-4444-444444444444",
        ]
        .into_iter()
        .map(|u| (u, 1))
        .collect()
    }
    #[test]
    fn aggregate_exact_key_dimensions_and_axis_unknown() {
        let db = db();
        let r = report(&db, &groups(), Instant::now() + Duration::from_secs(1)).unwrap();
        assert_eq!(r["people.face_geometry.key.exact_visible_still"], 3);
        assert_eq!(r["people.face_geometry.key.wrong_person"], 1);
        assert_eq!(r["people.face_geometry.xy.unit_range"], 2);
        assert_eq!(
            r["people.face_geometry.xy.invalid_or_outside_unit_range"],
            1
        );
        assert_eq!(r["people.face_geometry.dimensions.same_dimensions"], 1);
        assert_eq!(r["people.face_geometry.dimensions.swapped_dimensions"], 1);
        assert_eq!(r["people.face_geometry.dimensions.different_ratio"], 1);
        assert_eq!(r["people.face_geometry.orientation.value_5_8"], 1);
        assert_eq!(r["people.face_geometry.orientation.value_2_4"], 1);
        assert_eq!(r["people.face_geometry.adjustment.equal_nonnull"], 1);
        assert_eq!(r["people.face_geometry.adjustment.different"], 1);
        assert_eq!(r["people.face_geometry.direct_crop.reciprocal_mismatch"], 1);
        assert_eq!(
            r["people.face_geometry.direct_crop.blob_shape_candidate_only"],
            1
        );
        assert_eq!(r["people.face_geometry.render_basis_proven"], 0);
        assert!(!format!("{r:?}").contains("synthetic"));
        assert!(!format!("{r:?}").contains("11111111"));
    }
    #[test]
    fn hidden_and_ambiguous_schema_fail_closed() {
        let db = db();
        db.execute_batch("UPDATE ZDETECTEDFACE SET ZHIDDEN=1 WHERE Z_PK=10")
            .unwrap();
        let r = report(&db, &groups(), Instant::now() + Duration::from_secs(1)).unwrap();
        assert_eq!(r["people.face_geometry.key.face_unavailable"], 1);
        assert_eq!(r["people.face_geometry.key.exact_visible_still"], 2);
        db.execute_batch("ALTER TABLE ZDETECTEDFACE ADD COLUMN ZASSET INTEGER")
            .unwrap();
        assert!(report(&db, &groups(), Instant::now() + Duration::from_secs(1)).is_none());
    }
}
