"""Generate inert, deterministic tiny media fixtures (no external inputs)."""
import base64,struct,zlib,hashlib
from pathlib import Path
def box(name,payload):return struct.pack(">I4s",len(payload)+8,name)+payload
def full(name,flags,payload):return box(name,struct.pack(">I",flags)+payload)
def png(rank):
    # 16x16 RGB, unique generated pixels per fixture rank; valid CRCs.
    rows=b"".join(b"\0"+b"".join(bytes(((x*11+rank*17)%256,(y*13+rank*7)%256,(x+y+rank*3)%256)) for x in range(16)) for y in range(16))
    def chunk(name,raw):return struct.pack(">I",len(raw))+name+raw+struct.pack(">I",zlib.crc32(name+raw)&0xffffffff)
    return b"\x89PNG\r\n\x1a\n"+chunk(b"IHDR",struct.pack(">IIBBBBB",16,16,8,2,0,0,0))+chunk(b"IDAT",zlib.compress(rows,9))+chunk(b"IEND",b"")
def mov(seed):
    # QuickTime raw 24-bit RGB, 16x16, two 500 ms samples. No external codec.
    samples=[b"".join(bytes(((x*9+seed*23+frame*37)%256,(y*17+seed*11)%256,(x+y+frame*91)%256)) for y in range(16) for x in range(16)) for frame in range(2)]
    ft=box(b"ftyp",b"qt  "+b"\0"*4+b"qt  ");mdat=box(b"mdat",b"".join(samples))
    matrix=struct.pack(">9I",0x10000,0,0,0,0x10000,0,0,0,0x40000000)
    mvhd=full(b"mvhd",0,struct.pack(">4I",0,0,1000,1000)+struct.pack(">IHH",0x10000,0x100,0)+b"\0"*8+matrix+b"\0"*24+struct.pack(">I",2))
    tkhd=full(b"tkhd",7,struct.pack(">5I",0,0,1,0,1000)+b"\0"*8+struct.pack(">hhhh",0,0,0,0)+matrix+struct.pack(">II",16<<16,16<<16))
    mdhd=full(b"mdhd",0,struct.pack(">4IHH",0,0,1000,1000,0,0))
    hdlr=full(b"hdlr",0,b"\0"*4+b"vide"+b"\0"*12+b"Synthetic RGB\0")
    vmhd=full(b"vmhd",1,struct.pack(">4H",0,0,0,0))
    dref=full(b"dref",0,struct.pack(">I",1)+full(b"url ",1,b""));dinf=box(b"dinf",dref)
    compressor=b"\x0dSynthetic RGB"+b"\0"*(32-14)
    entry=b"\0"*6+struct.pack(">H",1)+b"\0"*16+struct.pack(">HHIIIH",16,16,0x00480000,0x00480000,0,1)+compressor+struct.pack(">Hh",24,-1)
    assert len(entry)==78
    stsd=full(b"stsd",0,struct.pack(">I",1)+box(b"raw ",entry))
    stts=full(b"stts",0,struct.pack(">III",1,2,500))
    stsc=full(b"stsc",0,struct.pack(">IIII",1,1,2,1))
    stsz=full(b"stsz",0,struct.pack(">II",len(samples[0]),2))
    stco=full(b"stco",0,struct.pack(">II",1,len(ft)+8))
    stbl=box(b"stbl",stsd+stts+stsc+stsz+stco)
    minf=box(b"minf",vmhd+dinf+stbl);mdia=box(b"mdia",mdhd+hdlr+minf);trak=box(b"trak",tkhd+mdia)
    return ft+mdat+box(b"moov",mvhd+trak)
JPEG=base64.b64decode("/9j/4AAQSkZJRgABAQEAYABgAAD/2wBDAAgGBgcGBQgHBwcJCQgKDBQNDAsLDBkSEw8UHRofHh0aHBwgJC4nICIsIxwcKDcpLDAxNDQ0Hyc5PTgyPC4zNDL/2wBDAQkJCQwLDBgNDRgyIRwhMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjL/wAARCAAQABADASIAAhEBAxEB/8QAHwAAAQUBAQEBAQEAAAAAAAAAAAECAwQFBgcICQoL/8QAtRAAAgEDAwIEAwUFBAQAAAF9AQIDAAQRBRIhMUEGE1FhByJxFDKBkaEII0KxwRVS0fAkM2JyggkKFhcYGRolJicoKSo0NTY3ODk6Q0RFRkdISUpTVFVWV1hZWmNkZWZnaGlqc3R1dnd4eXqDhIWGh4iJipKTlJWWl5iZmqKjpKWmp6ipqrKztLW2t7i5usLDxMXGx8jJytLT1NXW19jZ2uHi4+Tl5ufo6erx8vP09fb3+Pn6/8QAHwEAAwEBAQEBAQEBAQAAAAAAAAECAwQFBgcICQoL/8QAtREAAgECBAQDBAcFBAQAAQJ3AAECAxEEBSExBhJBUQdhcRMiMoEIFEKRobHBCSMzUvAVYnLRChYkNOEl8RcYGRomJygpKjU2Nzg5OkNERUZHSElKU1RVVldYWVpjZGVmZ2hpanN0dXZ3eHl6goOEhYaHiImKkpOUlZaXmJmaoqOkpaanqKmqsrO0tba3uLm6wsPExcbHyMnK0tPU1dbX2Nna4uPk5ebn6Onq8vP09fb3+Pn6/9oADAMBAAIRAxEAPwDzOx0Hp8n6V0tjoHT5P0rq7HQOnyfpXSWmiLGoZwAPeuqHLBc0nZI58nz3bU//2Q==",validate=True)
def resources(rank):
    if type(rank) is not int or not 0<=rank<65:raise ValueError("fixture rank")
    if rank==0:return ((1,1,JPEG),)
    if rank==1:return ((1,2,png(rank)),(3,5,mov(1)))
    if rank==2:return ((2,5,mov(2)),)
    return ((1,2,png(rank)),)
