import json, sys, urllib.request, time
vid, out = sys.argv[1], sys.argv[2]
ua='Mozilla/5.0 (Macintosh; Intel Mac OS X 15_7_3) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15'
c={'clientName':'VISIONOS','clientVersion':'1.02','deviceMake':'Apple','deviceModel':'RealityDevice17,1','osName':'visionOS','osVersion':'26.5.23O471','hl':'en'}
wr={'clientName':'WEB_REMIX','clientVersion':'1.20261201.01.00','hl':'en'}
h=json.load(urllib.request.urlopen(urllib.request.Request('https://music.youtube.com/youtubei/v1/browse?prettyPrint=false',data=json.dumps({'context':{'client':wr},'browseId':'FEmusic_home'}).encode(),headers={'Content-Type':'application/json','Origin':'https://music.youtube.com'}),timeout=20))
vd=h['responseContext']['visitorData']
req=urllib.request.Request('https://www.youtube.com/youtubei/v1/player?prettyPrint=false',data=json.dumps({'context':{'client':c},'videoId':vid,'contentCheckOk':True,'racyCheckOk':True}).encode(),headers={'Content-Type':'application/json','User-Agent':ua,'X-YouTube-Client-Name':'101','X-YouTube-Client-Version':'1.02','X-Goog-Visitor-Id':vd})
p=json.load(urllib.request.urlopen(req,timeout=20)); print(p.get('playabilityStatus'))
f=[f for f in p['streamingData']['adaptiveFormats'] if f['itag']==140][0]
print('len',f.get('contentLength'),'mime',f['mimeType'])
data=b""#urllib.request.urlopen(urllib.request.Request(f['url'],headers={'User-Agent':ua}),timeout=60).read()
#,'in',round(time.time()-t,1),'s')
#open(out,'wb').write(data)
# chunked
n=int(f['contentLength']); t=time.time(); got=0; CH=1<<20
while got<n:
    r=urllib.request.urlopen(urllib.request.Request(f['url']+f'&range={got}-{min(n,got+CH)-1}',headers={'User-Agent':ua}),timeout=60).read(); got+=len(r)
print('chunked &range=',got,'in',round(time.time()-t,1),'s')
t=time.time(); got=0
while got<n:
    r=urllib.request.urlopen(urllib.request.Request(f['url'],headers={'User-Agent':ua,'Range':f'bytes={got}-{min(n,got+CH)-1}'}),timeout=60).read(); got+=len(r)
print('chunked Range hdr',got,'in',round(time.time()-t,1),'s')
