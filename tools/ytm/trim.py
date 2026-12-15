"""Shrink live InnerTube responses into small, structure-preserving test fixtures."""
import json, sys, os
DROP = {'trackingParams','clickTrackingParams','loggingContext','menu','accessibility','accessibilityData','loggingDirectives',
        'overlay','badges','thumbnailOverlay','serviceTrackingParams','responseId','frameworkUpdates','background','microformat',
        'feedbackTokens','playbackTracking','attestation','adBreakHeartbeatParams','playerConfig','storyboards','heartbeatParams',
        'trackingUrl','adPlacements','playerAds','captions','annotations','endscreen','cards','messages','reportFormModalRenderer',
        'contentRating','dataSyncId','queueContextParams','continuations','itemHeading','shareEntityServiceEndpoint','commandMetadata'}
def trim(o, keep):
    if isinstance(o, dict):
        return {k: trim(v, keep) for k, v in o.items() if k not in DROP}
    if isinstance(o, list):
        return [trim(x, keep) for x in o[:keep]]
    return o
src, dst = sys.argv[1], sys.argv[2]
KEEP = int(os.environ.get("KEEP", "5"))
os.makedirs(dst, exist_ok=True)
for name in sys.argv[3:]:
    d = json.load(open(f'{src}/{name}.json'))
    if 'streamingData' in d:
        sd = d['streamingData']; sd.pop('formats', None)
        sd['adaptiveFormats'] = [f for f in sd.get('adaptiveFormats', []) if f.get('itag') in (140, 251, 139)]
        for f in sd['adaptiveFormats']: f['url'] = 'https://rr1---sn-mock.googlevideo.com/videoplayback?itag=%s&expire=1&id=REDACTED' % f['itag']
        sd.pop('serverAbrStreamingUrl', None); sd.pop('hlsManifestUrl', None); sd.pop('expiresInSeconds', None)
    json.dump(trim(d, KEEP), open(f'{dst}/{name}.json', 'w'), separators=(',', ':'))
    print(name, os.path.getsize(f'{dst}/{name}.json'))
