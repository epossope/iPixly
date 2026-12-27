import argparse,subprocess,tempfile,pathlib,base64,struct,hashlib,json,os
parser=argparse.ArgumentParser(description="Synthetic local MOV display-matrix regression; no user media")
parser.add_argument("--ffmpeg",required=True); parser.add_argument("--exe",required=True); args=parser.parse_args()
ff=str(pathlib.Path(args.ffmpeg).resolve(strict=True)); exe=str(pathlib.Path(args.exe).resolve(strict=True)); failures=0
def run(args,**kwargs):
 return subprocess.run(args,stdin=kwargs.pop('stdin',subprocess.DEVNULL),stdout=subprocess.PIPE,stderr=subprocess.PIPE,timeout=15,creationflags=0x08000000,**kwargs)
def enc(args):
 r=run([ff,'-hide_banner','-loglevel','error','-nostdin','-y']+args)
 if r.returncode: raise RuntimeError('ffmpeg fixture error')
def dims(png): return struct.unpack('>II',png[16:24]) if png.startswith(b'\x89PNG\r\n\x1a\n') else None
def pixels(png):
 r=run([ff,'-hide_banner','-loglevel','error','-i','pipe:0','-frames:v','1','-f','rawvideo','-pix_fmt','rgb24','pipe:1'],input=png,stdin=None)
 if r.returncode: raise RuntimeError('png decode failed')
 w,h=dims(png); return w,h,[tuple(r.stdout[(int(y*h)*w+int(x*w))*3:(int(y*h)*w+int(x*w))*3+3]) for x,y in [(0.25,0.25),(0.75,0.25),(0.25,0.75),(0.75,0.75)]]
with tempfile.TemporaryDirectory(prefix='ipixly-video-orient-',dir=None) as d:
 d=pathlib.Path(d);base=d/'base.mp4'
 enc(['-f','lavfi','-i','color=c=red:s=128x72:r=2:d=1,drawbox=x=64:y=0:w=64:h=36:color=green:t=fill,drawbox=x=0:y=36:w=64:h=36:color=blue:t=fill,drawbox=x=64:y=36:w=64:h=36:color=yellow:t=fill','-threads','1','-c:v','libx264','-pix_fmt','yuv420p',str(base)])
 for label,args in [('identity',[]),('rotate90',['-display_rotation','90']),('rotate180',['-display_rotation','180']),('rotate270',['-display_rotation','270']),('hflip',['-display_hflip']),('vflip',['-display_vflip']),('rot90_hflip',['-display_rotation','90','-display_hflip']),('rot90_vflip',['-display_rotation','90','-display_vflip'])]:
  file=d/(label+'.mov');enc(args+['-i',str(base),'-map','0:v:0','-c','copy',str(file)])
  before=hashlib.sha256(file.read_bytes()).digest()
  ref=run([ff,'-hide_banner','-loglevel','error','-nostdin','-i',str(file),'-frames:v','1','-f','image2pipe','-vcodec','png','pipe:1'])
  with open(file,'rb') as fh: worker=run([exe,'--thumbnail-worker','mov','256'],stdin=fh)
  if worker.returncode or not worker.stdout.startswith(b'data:image/png;base64,'):
   print(json.dumps({'case':label,'worker_exit':worker.returncode,'decoded':False}),flush=True);failures+=1;continue
  png=base64.b64decode(worker.stdout.split(b',',1)[1]);a=pixels(ref.stdout);b=pixels(png)
  # compare color classes rather than minor YUV conversion differences
  delta=max(abs(c1-c2) for x,y in zip(a[2],b[2]) for c1,c2 in zip(x,y)); match=a[:2]==b[:2] and delta<=30; unchanged=before==hashlib.sha256(file.read_bytes()).digest(); print(json.dumps({'case':label,'reference_dimensions':a[:2],'worker_dimensions':b[:2],'color_error':delta,'match':match,'source_unchanged':unchanged}),flush=True); failures+=int(not (match and unchanged))
raise SystemExit(1 if failures else 0)
