"""Fixed synthetic subprocess for cross-language receipt proof, no arguments/network."""
import hashlib,struct,sys,zlib
from test_rendition_candidate import synthetic
from test_multi_original_iteration import make,page
from rendition_transport_fixture import FixtureTransport,FixtureResponse

def chunk(kind,data):
    return struct.pack(">I",len(data))+kind+data+struct.pack(">I",zlib.crc32(kind+data))
def png():
    # Actual valid 2x2 RGB red/blue/green/white fixture, not user media.
    return b"\x89PNG\r\n\x1a\n"+chunk(b"IHDR",struct.pack(">IIBBBBB",2,2,8,2,0,0,0))+chunk(b"IDAT",zlib.compress(b"\0\xff\0\0\0\0\xff\0\0\xff\0\xff\xff\xff"))+chunk(b"IEND",b"")

def run():
    a,m=synthetic();body=png();f=m["fields"];f["resJPEGMedFileType"]["value"]="public.png"
    resource=f["resJPEGMedRes"]["value"];resource["size"]=len(body)
    it=make(1);req=it.next_request()
    with FixtureTransport(it,req,page(a,m),b"x"*32,1) as transport:
        grant=transport.grants()[0]
        response=FixtureResponse(resource["downloadURL"],200,{"Content-Length":str(len(body)),"Content-Type":"image/png"},(body,))
        transport.stage(grant,response)
        def export(receipt,held):
            c=receipt.candidate
            # Fixture-only fixed separate framing: magic, native challenge,
            # epoch, scoped source commitments, explicit nonoriginal tier,
            # UTI, exact byte length, worker digest, retained payload.
            header=struct.pack("<8s32sQ32s32s32s32s32s32sBBQ32s",b"IPXRND01",grant.operation,grant.epoch,
                *(bytes.fromhex(x) for x in (c.scope.account,c.scope.library,c.scope.zone,c.asset,c.master,c.generation)),
                2,2,receipt.size,receipt.sha256)
            sys.stdout.buffer.write(header)
            while (b:=held.read(65536)):sys.stdout.buffer.write(b)
        transport.verify(grant,_fixture_export=export)
    if it.accept_page(req,page(a,m)) or it.no_new([]):raise RuntimeError("original gap lost")

if __name__=="__main__":
    if len(sys.argv)!=1:raise SystemExit(2)
    run()
