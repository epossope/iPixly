"""Actual upstream count plan shape proof, no network/owner input."""
import sys,unittest,json,hashlib
# Reuse dedicated-process audit hook and verified prepared module import.
from test_prepared_actual import PreparedActualTests,PreparedGate,Session,Request,Response,patch,baseline,denied
from pyicloud_ipd.services.photos import PhotoAlbum,PhotoLibrary
from metadata_probe import primary_count_plan,fetch_count,COLLECTION
from requests.structures import CaseInsensitiveDict
import io

class ActualMetadataTests(PreparedActualTests):
    def test_count_matches_actual_upstream_shape_and_prepared_send(self):
        svc,gate=self.service()
        root="https://p123-ckdatabasews.icloud.com"
        plan=primary_count_plan(root,svc.params)
        album=PhotoAlbum({**svc.params,"remapEnums":True,"getCurrentSyncToken":True},svc.session,
                         root+"/database/1/com.apple.photos.cloud/production/private","",
                         PhotoLibrary.WHOLE_COLLECTION["list_type"],
                         PhotoLibrary.WHOLE_COLLECTION["obj_type"],zone_id={"zoneName":"PrimarySync"})
        self.assertEqual(COLLECTION,PhotoLibrary.WHOLE_COLLECTION["obj_type"])
        self.assertEqual(json.dumps(album._count_query_gen(album.obj_type)),plan.count_body)
        calls=[]
        def send(session,request,**kw):
            calls.append(request.url)
            self.assertTrue(kw["stream"]);self.assertFalse(kw["allow_redirects"])
            if len(calls)==1:
                self.assertEqual(request.url,plan.index_url)
                data={"records":[{"fields":{"state":{"value":"FINISHED"}}}]}
            else:
                self.assertEqual(request.url,plan.count_url)
                data={"batch":[{"records":[{"fields":{"itemCount":{"value":654}}}]}]}
            b=json.dumps(data).encode("utf8");r=Response();r.status_code=200
            r.url=request.url;r.request=request
            r.headers=CaseInsensitiveDict({"Content-Type":"application/json","Content-Length":str(len(b))});r.raw=io.BytesIO(b)
            return r
        with patch.object(Session,"send",autospec=True,side_effect=send):
            self.assertEqual(fetch_count(svc.session,gate,plan),654)
        self.assertEqual(len(calls),2)
        self.assertEqual(tuple(denied),baseline)
if __name__=="__main__":unittest.main()
