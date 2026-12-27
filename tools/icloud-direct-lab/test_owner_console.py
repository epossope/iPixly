"""Mock native Win32 console operations; no user console, credentials or network."""
import ctypes as c
from unittest import TestCase,main
from unittest.mock import patch
from contextlib import redirect_stdout
import io
from owner_console import local_secret,parse_console_line
from offline_lab import Refused

class Fn:
    def __init__(self,f):self.f=f
    def __call__(self,*a):return self.f(*a)

class Fixture:
    def __init__(self,*,handles=True,visible=True,echo=True,line=True,read=True,restore=True,value="synthetic\r\n"):
        self.mode=7;self.reads=0;self.sets=[];self.buf=None
        def get_mode(h,p):
            if not handles:return 0
            p._obj.value=self.mode if h==1 else 3
            return 1
        def set_mode(h,m):
            self.sets.append(m)
            if len(self.sets)>1 and not restore:return 0
            self.mode=m if echo else m|4
            if not line:self.mode&=~2
            return 1
        def read_line(h,buf,n,p,_):
            self.reads+=1;self.buf=buf
            if not read:return 0
            if len(value)<=n:
                for i,ch in enumerate(value):buf[i]=ch
            p._obj.value=len(value)
            return 1
        self.k=type("K",(),{})();self.u=type("U",(),{})()
        self.k.GetStdHandle=Fn(lambda h:1 if h==(-10&0xffffffff) else 2)
        self.k.GetConsoleMode=Fn(get_mode)
        self.k.SetConsoleMode=Fn(set_mode)
        self.k.GetConsoleWindow=Fn(lambda:123)
        self.k.ReadConsoleW=Fn(read_line)
        self.u.IsWindowVisible=Fn(lambda h:visible)
    def invoke(self,report):
        with patch("owner_console.c.WinDLL",side_effect=lambda name,**kwargs:self.k if name=="kernel32" else self.u),redirect_stdout(io.StringIO()) as out:
            try:return local_secret("fixture prompt",12,report)
            finally:
                assert "synthetic" not in out.getvalue()

class Tests(TestCase):
    def test_visible_noecho_line_input_and_restoration(self):
        f=Fixture();st=[]
        self.assertEqual(f.invoke(st.append),"synthetic")
        self.assertEqual(st,["handles","visibility","echo","prompt","read","line"])
        self.assertEqual(f.sets,[3,7]);self.assertEqual(f.reads,1)
        self.assertEqual(f.buf[:], "\0"*15)
    def test_fail_before_read_on_handles_visibility_or_echo(self):
        for kwargs,stage in (({"handles":False},"handles"),({"visible":False},"visibility"),
                              ({"echo":False},"echo"),({"line":False},"echo")):
            f=Fixture(**kwargs);st=[]
            with self.assertRaises(Refused):f.invoke(st.append)
            self.assertEqual(st[-1],stage);self.assertEqual(f.reads,0)
    def test_failed_read_and_bad_line_zero_and_restore(self):
        for kwargs,stage in (({"read":False},"read"),({"value":"synthetic"},"line"),({"value":"\r\n"},"line"),
                             ({"value":"x\0y\r\n"},"line"),({"value":"x"*16+"\r\n"},"line")):
            f=Fixture(**kwargs);st=[]
            with self.assertRaises(Refused):f.invoke(st.append)
            self.assertEqual(st[-1],stage);self.assertEqual(f.sets,[3,7]);self.assertEqual(f.buf[:],"\0"*15)
    def test_restore_refusal_is_fixed_stage(self):
        f=Fixture(restore=False);st=[]
        with self.assertRaises(Refused):f.invoke(st.append)
        self.assertEqual(st[-1],"restore");self.assertEqual(f.buf[:],"\0"*15)
    def test_line_terminator_only_and_no_credential_trimming(self):
        for ending in ("\r","\n","\r\n"):
            self.assertEqual(parse_console_line("  synthetic "+ending,20),"  synthetic ")
        for value in ("","\n","bad\nextra\n","bad\0\n","two\r\n\r\n","longer\n"):
            with self.assertRaises(Refused):parse_console_line(value,5)

if __name__=="__main__":main()
