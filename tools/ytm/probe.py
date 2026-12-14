"""Anonymous InnerTube probe: which no-JS clients hand out itag 140, and what browse/search look like."""
import json, sys, urllib.request, os
OUT = sys.argv[1]
os.makedirs(OUT, exist_ok=True)
CLIENTS = {
 'visionos': (101, {'clientName':'VISIONOS','clientVersion':'1.02','deviceMake':'Apple','deviceModel':'RealityDevice17,1','osName':'visionOS','osVersion':'26.5.23O471','hl':'en'},
   'Mozilla/5.0 (Macintosh; Intel Mac OS X 15_7_3) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15'),
 'ios_producer': (92, {'clientName':'IOS_PRODUCER','clientVersion':'0.147.945','deviceMake':'Apple','deviceModel':'iPhone16,2','osName':'iPhone','osVersion':'18.3.2.22D82','hl':'en'},
   'com.google.ios.youtubeproducer/0.147.945 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)'),
 'android_vr': (28, {'clientName':'ANDROID_VR','clientVersion':'1.65.10','deviceMake':'Oculus','deviceModel':'Quest 3','androidSdkVersion':32,'osName':'Android','osVersion':'12L','hl':'en'},
   'com.google.android.apps.youtube.vr.oculus/1.65.10 (Linux; U; Android 12L; eureka-user Build/SQ3A.220605.009.A1) gzip'),
}
def post(host, ep, body, headers):
    req = urllib.request.Request(f'https://{host}/youtubei/v1/{ep}?prettyPrint=false', data=json.dumps(body).encode(), headers={'Content-Type':'application/json', **headers})
    with urllib.request.urlopen(req, timeout=20) as r:
        return json.load(r)
WR = {'clientName':'WEB_REMIX','clientVersion':'1.20261201.01.00','hl':'en','gl':'US'}
wh = {'Origin':'https://music.youtube.com','Referer':'https://music.youtube.com/','User-Agent':'Mozilla/5.0 (X11; Linux x86_64; rv:140.0) Gecko/20100101 Firefox/140.0','X-YouTube-Client-Name':'67','X-YouTube-Client-Version':WR['clientVersion']}
def save(name, d):
    json.dump(d, open(f'{OUT}/{name}.json','w'), indent=1)
home = post('music.youtube.com','browse',{'context':{'client':WR},'browseId':'FEmusic_home'},wh); save('home',home)
search = post('music.youtube.com','search',{'context':{'client':WR},'query':'daft punk','params':'EgWKAQIIAWoMEA4QChADEAQQCRAF'},wh); save('search_songs',search)
search_all = post('music.youtube.com','search',{'context':{'client':WR},'query':'daft punk'},wh); save('search_all',search_all)
s = json.dumps(search)
import re
vids = re.findall(r'"videoId": ?"([\w-]{11})"', s)
albums = re.findall(r'"browseId": ?"(MPREb[\w-]+)"', json.dumps(search_all))
artists = re.findall(r'"browseId": ?"(UC[\w-]+)"', json.dumps(search_all))
plists = re.findall(r'"browseId": ?"(VL[\w-]+)"', json.dumps(home))
print('videos', vids[:3], 'albums', albums[:2], 'artists', artists[:2], 'playlists', plists[:2])
if albums: save('album', post('music.youtube.com','browse',{'context':{'client':WR},'browseId':albums[0]},wh))
if artists: save('artist', post('music.youtube.com','browse',{'context':{'client':WR},'browseId':artists[0]},wh))
if plists: save('playlist', post('music.youtube.com','browse',{'context':{'client':WR},'browseId':plists[0]},wh))
if vids: save('next', post('music.youtube.com','next',{'context':{'client':WR},'videoId':vids[0],'playlistId':'RDAMVM'+vids[0]},wh))
vd = home.get('responseContext',{}).get('visitorData')
for vid in vids[:2]:
  for name,(num,client,ua) in CLIENTS.items():
    h = {'User-Agent':ua,'X-YouTube-Client-Name':str(num),'X-YouTube-Client-Version':client['clientVersion'],'Origin':'https://www.youtube.com'}
    if vd: h['X-Goog-Visitor-Id']=vd
    try:
        p = post('www.youtube.com','player',{'context':{'client':client},'videoId':vid,'contentCheckOk':True,'racyCheckOk':True,'playbackContext':{'contentPlaybackContext':{'html5Preference':'HTML5_PREF_WANTS'}}},h)
    except Exception as e:
        print(vid,name,'ERR',e); continue
    st = p.get('playabilityStatus',{}).get('status')
    fm = p.get('streamingData',{}).get('adaptiveFormats',[])
    f140 = [f for f in fm if f.get('itag')==140]
    url = f140[0].get('url') if f140 else None
    ok = None
    if url:
        try:
            r = urllib.request.urlopen(urllib.request.Request(url, headers={'User-Agent':ua,'Range':'bytes=0-65535'}), timeout=20)
            ok = (r.status, len(r.read()))
        except Exception as e: ok = str(e)
    print(vid, name, st, 'itag140' if f140 else 'no140', 'cipher' if f140 and not url else '', 'fetch', ok)
    if vid==vids[0]:
        # redact URLs before saving
        for f in fm: 
            if 'url' in f: f['url']='https://REDACTED/videoplayback?itag=%s'%f.get('itag')
        p.pop('playerConfig',None); p.pop('storyboards',None); p.pop('heartbeatParams',None)
        save('player_'+name, p)
