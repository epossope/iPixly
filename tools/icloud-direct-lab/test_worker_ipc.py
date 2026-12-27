import io,struct,unittest
from worker_ipc import *
from worker_ipc_child import run

class Tests(unittest.TestCase):
    def buffers(self,parent=True,raw=b""):
        source=io.BytesIO(raw);sink=[]
        return Channel(lambda n:source.read(min(n,3)),sink.append,parent=parent),sink
    def frames(self,rows,parent=True):
        c,out=self.buffers(parent)
        for kind,payload in rows:c.send(kind,payload)
        return b"".join(out)
    def test_grant_and_ack_identity(self):
        g=fixture_grant(b"g"*32,7)
        self.assertEqual(Grant.unpack(g.pack()),g)
        check_ack(ack(g.operation,42),g.operation,42)
        for bad in (g.pack()+b"x",g.pack()[:-1],b"x"):
            with self.assertRaises(ProtocolError):Grant.unpack(bad)
        with self.assertRaises(ProtocolError):check_ack(ack(g.operation,42),g.operation,43)
        with self.assertRaises(ProtocolError):check_ack(ack(g.operation,42),b"h"*32,42)
    def test_complete_synthetic_schedule_fragmented(self):
        g=fixture_grant(b"g"*32)
        raw=self.frames([(Type.HELLO,g.pack()),(Type.SIGN_IN,b""),
            (Type.LOGIN_SECRET,login_secret("fixture@example.invalid","synthetic-only")),
            (Type.CODE_SECRET,"123456".encode("utf-16-le")),(Type.FETCH,b""),(Type.COUNT,b""),
            (Type.VALIDATE,b""),(Type.FETCH,b""),(Type.FETCH,b""),(Type.CLOSE,b"")])
        child,out=self.buffers(False,raw);run(child,99);wire=b"".join(out)
        self.assertNotIn(b"synthetic-only",wire);self.assertNotIn("synthetic-only".encode("utf-16-le"),wire)
        parent,_=self.buffers(True,wire)
        t,b=parent.receive();self.assertIs(t,Type.HELLO_ACK);check_ack(b,g.operation,99)
        self.assertEqual(parent.receive(),(Type.PROMPT,b"\x01"));self.assertEqual(parent.receive(),(Type.PROMPT,b"\x02"))
        phases=[]
        for _ in range(7):
            t,b=parent.receive();self.assertIs(t,Type.RESULT);phases.append(Result.unpack(b))
        self.assertEqual([r.phase for r in phases],[Phase.AUTHENTICATED,Phase.WRONG_ORDER,Phase.COUNT,Phase.SELECTED,Phase.VERIFIED,Phase.WRONG_ORDER,Phase.CLOSE_ACCEPTED])
        self.assertEqual(phases[2].count,42);self.assertEqual(phases[4].verified,g.size)
    def test_cancel_before_secret(self):
        g=fixture_grant(b"g"*32)
        raw=self.frames([(Type.HELLO,g.pack()),(Type.SIGN_IN,b""),(Type.CANCEL,b"")])
        child,out=self.buffers(False,raw);run(child,99)
        parent,_=self.buffers(True,b"".join(out));parent.receive();parent.receive()
        self.assertEqual(Result.unpack(parent.receive()[1]).state,State.CANCELLED)
    def test_unsolicited_secret_and_wrong_reference_fail(self):
        g=fixture_grant(b"g"*32)
        for rows in ([(Type.HELLO,g.pack()),(Type.LOGIN_SECRET,login_secret("fixture@example.invalid","synthetic-only"))],
                     [(Type.HELLO,Grant(g.operation,g.epoch,g.size,g.minute,g.sha256,"OTHER.HEIC").pack())]):
            child,_=self.buffers(False,self.frames(rows))
            with self.assertRaises(ProtocolError):run(child,99)
    def test_header_replay_direction_length_and_payload(self):
        raw=self.frames([(Type.COUNT,b""),(Type.CLOSE,b"")])
        bad=[HEADER.pack(MAGIC,VERSION,int(Type.COUNT),0,1,MAX_FRAME+1),
             HEADER.pack(MAGIC,VERSION,int(Type.COUNT),1,1,0),
             HEADER.pack(MAGIC,VERSION,int(Type.COUNT),0,2,0),
             HEADER.pack(b"BAD!",VERSION,int(Type.COUNT),0,1,0),
             HEADER.pack(MAGIC,VERSION,int(Type.RESULT),0,1,0),
             HEADER.pack(MAGIC,VERSION,int(Type.COUNT),0,1,1)+b"x"]
        for b in bad:
            child,_=self.buffers(False,b)
            with self.assertRaises(ProtocolError):child.receive()
            with self.assertRaises(ProtocolError):child.receive()
        child,_=self.buffers(False,raw[:HEADER.size]*2)
        self.assertEqual(child.receive()[0],Type.COUNT)
        with self.assertRaises(ProtocolError):child.receive()
        child,_=self.buffers(False,raw[:-1])
        child.receive()
        with self.assertRaises(ProtocolError):child.receive()
    def test_secret_shape_and_result_shape(self):
        for raw in (struct.pack("<HH",1,1)+b"\x00\xd8x\x00",
                    struct.pack("<HH",1,1)+b"\x00\x00x\x00",
                    struct.pack("<HH",0,1)+b"x\x00"):
            with self.assertRaises(ProtocolError):parse_login(raw)
        for code in ("12345","12345x","１２３４５６"):
            with self.assertRaises(ProtocolError):parse_code(code.encode("utf-16-le"))
        for r in (Result(Status.OK,State.READY,Phase.COUNT),
                  Result(Status.REFUSED,State.READY,Phase.COUNT,count=42),
                  Result(Status.OK,State.READY,Phase.VERIFIED,verified=MAX_BYTES+1)):
            with self.assertRaises(ProtocolError):r.pack()
        valid=Result(Status.OK,State.READY,Phase.COUNT,count=42).pack()
        with self.assertRaises(ProtocolError):Result.unpack(valid+b"x")
        with self.assertRaises(ProtocolError):Result.unpack(valid[:4]+b"\x01"+valid[5:])
    def test_frame_count_budget(self):
        c,out=self.buffers(True)
        for i in range(MAX_FRAMES):c.send(Type.COUNT)
        with self.assertRaises(ProtocolError):c.send(Type.COUNT)
if __name__=="__main__":unittest.main()