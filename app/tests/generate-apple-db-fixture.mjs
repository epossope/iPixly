import fs from 'node:fs';
import path from 'node:path';
import { DatabaseSync } from 'node:sqlite';
// All data below are synthetic literals. Never read an existing Apple database.
const [scratch,dest] = process.argv.slice(2);
const base=path.join(scratch,'fixture.sqlite');
if(fs.existsSync(base))throw Error('scratch database already exists');
fs.mkdirSync(dest,{recursive:true});
const db=new DatabaseSync(base);
db.exec(`CREATE TABLE ZASSET (Z_PK INTEGER PRIMARY KEY,ZDIRECTORY TEXT,ZFILENAME TEXT,
 ZHIDDEN INTEGER,ZTRASHEDSTATE INTEGER,ZDATECREATED REAL,ZFAVORITE INTEGER,ZKINDSUBTYPE INTEGER,
 ZAVALANCHEUUID TEXT,ZVISIBILITYSTATE INTEGER);
 INSERT INTO ZASSET VALUES(1,'DCIM/100APPLE','SYNTHETIC.HEIC',0,0,0,0,2,NULL,NULL);`);
db.exec('PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0; UPDATE ZASSET SET ZHIDDEN=1 WHERE Z_PK=1;');
const state=db.prepare("SELECT COUNT(*) AS n, SUM(CASE WHEN ZFILENAME='SYNTHETIC.HEIC' AND ZHIDDEN=1 THEN 1 ELSE 0 END) AS expected FROM ZASSET").get();
if(state.n!==1||state.expected!==1)throw Error('synthetic WAL validation failed');
fs.copyFileSync(base,path.join(dest,'apple_metadata_db.bin'),fs.constants.COPYFILE_EXCL);
fs.copyFileSync(base+'-wal',path.join(dest,'apple_metadata_wal.bin'),fs.constants.COPYFILE_EXCL);
db.close();
console.log('synthetic DB+WAL generated: one exact expected row, hidden only in WAL');
