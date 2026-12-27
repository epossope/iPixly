from unittest import TestCase,main
from unittest.mock import patch
from metadata_probe import primary_count_plan,fetch_count,run_real
from prepared_gate import PreparedGate
from offline_lab import Refused
from metadata_login_child import owner_count_only
class Response:
    def __init__(self,data):self.data=data
    def json(self):return self.data
class Session:
    def __init__(self,state,count):self.state=state;self.count=count;self.calls=[]
    def post(self,url,data,headers):
        self.calls.append((url,data))
        if len(self.calls)==1:return Response({"records":[{"fields":{"state":{"value":self.state}}}]})
        return Response({"batch":[{"records":[{"fields":{"itemCount":{"value":self.count}}}]}]})
class MetadataTests(TestCase):
    def setUp(self):self.plan=primary_count_plan("https://p123-ckdatabasews.icloud.com",{"clientId":"fake"})
    def test_source_root_strict(self):
        for url in ("http://ckdatabasews.icloud.com","https://ckdatabasews.icloud.com.evil.invalid",
                    "https://u@ckdatabasews.icloud.com","https://ckdatabasews.icloud.com/path","https://other.invalid"):
            with self.assertRaises(Refused):primary_count_plan(url,{})
    def test_index_then_count_only(self):
        s=Session("FINISHED",654);gate=PreparedGate()
        self.assertEqual(fetch_count(s,gate,self.plan),654)
        self.assertEqual(len(s.calls),2)
        self.assertIn("/production/private/",s.calls[0][0])
        self.assertIn("PrimarySync",s.calls[0][1])
        self.assertIn("WithoutHiddenOrDeleted",s.calls[1][1])
    def test_incomplete_index_refuses_count(self):
        s=Session("RUNNING",654)
        with self.assertRaises(Refused):fetch_count(s,PreparedGate(),self.plan)
        self.assertEqual(len(s.calls),1)
    def test_bad_count_refused_and_live_gate_closed(self):
        with self.assertRaises(Refused):fetch_count(Session("FINISHED",True),PreparedGate(),self.plan)
        with patch("metadata_probe.LIVE_METADATA_ENABLED",False):
            with self.assertRaises(Refused):run_real()
        with patch("metadata_login_child.LIVE_METADATA_ENABLED",False):
            with self.assertRaises(Refused):owner_count_only()
if __name__=="__main__":main()
