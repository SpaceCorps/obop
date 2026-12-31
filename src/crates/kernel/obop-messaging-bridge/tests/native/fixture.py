"""Real OBOP HTTP integration in a synthetic localhost-only sandbox.

This script must never point to a real instance. See docs/testing.md.
"""
import base64, hashlib, hmac, json, struct, time, urllib.error, urllib.request, os
BASE="http://127.0.0.1:"+str(int(os.getenv("OBOP_FIXTURE_PORT","17897")))
PW="OBOP-test-only-LongPass-2026"
def post(path,data=None,token=None,raw=None,headers=None):
    if not BASE.startswith("http://127.0.0.1:"):raise RuntimeError("local only")
    h={"Content-Type":"application/json"};h.update(headers or {})
    if token:h["Authorization"]="Bearer "+token
    req=urllib.request.Request(BASE+path,data=raw if raw is not None else json.dumps(data or {}).encode(),headers=h,method="POST")
    try:
        with urllib.request.urlopen(req,timeout=10) as r:return r.status,json.loads(r.read())
    except urllib.error.HTTPError as ex:return ex.code,json.loads(ex.read())
def login(user):
    status,d=post("/api/auth/login",{"username":user,"password":PW})
    assert status==200,(user,status)
    assert "token" in d
    token=d["token"]
    if d.get("mfa_enrolment_required"):
        status,m=post("/api/auth/mfa/begin",{},token);assert status==200
        secret=m["secret"];key=base64.b32decode(secret+"="*((8-len(secret)%8)%8))
        counter=int(time.time())//m["period"];mac=hmac.new(key,struct.pack(">Q",counter),hashlib.sha1).digest()
        x=mac[-1]&15;code=str((struct.unpack(">I",mac[x:x+4])[0]&0x7fffffff)%(10**m["digits"])).zfill(m["digits"])
        status,answer=post("/api/auth/mfa/confirm",{"code":code},token)
        assert status==200,(status,answer.get("code"),answer.get("error"))
        token=answer.get("token",token)
    return token
def call(token,model,method,data=None,expected=(200,)):
    status,response=post(f"/api/{model}/{method}",data,token)
    assert status in expected,(model,method,status,response.get("code"),response.get("error"))
    return response.get("value",response)
def denied(token,model,method,data):
    status,response=post(f"/api/{model}/{method}",data,token)
    assert status in (400,403,404,409),(model,method,status)
    return status

# Test-only protocol counterpart, no provider service or production network destination.
class protocol:
    @staticmethod
    def message(origin,scope,channel,external_id,sender_id,sender_name,content):
        event_key=hashlib.sha256(json.dumps([origin,scope,channel,external_id],separators=(",",":")).encode()).hexdigest()
        return dict(event_key=event_key,external_event_id=external_id,source_channel=channel,origin=origin,sender_id=sender_id,sender_name=sender_name,content=content)
    @staticmethod
    def headers(secret,id,raw):
        ts=str(int(time.time()));signature=base64.b64encode(hmac.new(secret.encode(),id.encode()+b"."+ts.encode()+b"."+raw,hashlib.sha256).digest()).decode()
        return {"webhook-id":id,"webhook-timestamp":ts,"webhook-signature":"v1,"+signature}

admin=login('fixture-admin');reader=login('fixture-reader')
call(admin,'provider_policy','create',{'provider':'webhook_in','enabled':True,'users_may_use':True,'dpa_recorded':True})
secret='synthetic-provider-only-signature-secret-2026'
for p in ['discord','telegram','whatsapp','instagram']:
 prefix=p+'_connector';msg=prefix+'_message';channel_model=prefix+'_channel';route_model=prefix+'_route';outbound=prefix+'_outbound'
 fields=['event_key','external_event_id','source_channel','origin','sender_id','sender_name','content']
 conn=call(admin,'connection','create',{'name':'Fixture '+p,'provider':'webhook_in','config':json.dumps({'target_model':msg,'mapping':''}),'credentials':json.dumps({'signing_secret':secret}),'field_allowlist':json.dumps({msg:fields})})
 cid=conn['id'];call(admin,'consent','create',{'connection':cid,'purpose':'Synthetic native extension test','legal_basis':'contract'});call(admin,'connection','connect',{'id':cid})
 ch=call(admin,channel_model,'create',{'name':'Test '+p,'channel_key':'fixture.'+p,'connection_id':cid,'provider':p,'direction':'inbound','visibility':'private','enabled':True});ch_id=ch['id']
 assert ch['connection_id']==cid
 data=protocol.message(p,'fixture.'+p,ch_id,'event-1','user-1','Test user','Synthetic message')
 raw=json.dumps(data).encode();headers=protocol.headers(secret,data['event_key'],raw)
 assert post('/hooks/in/'+cid,raw=raw,headers={**headers,'webhook-signature':'v1,invalid'})[0]==401
 status,ans=post('/hooks/in/'+cid,raw=raw,headers=headers);assert status==202 and ans.get('accepted')==1,(p,status,ans)
 assert post('/hooks/in/'+cid,raw=raw,headers=headers)[0]==401
 rows=call(admin,msg,'list',{'filter':[{'field':'event_key','op':'eq','value':data['event_key']}]});assert len(rows)==1
 denied(reader,msg,'update',{'id':rows[0]['id'],'content':'tampered'});denied(admin,msg,'update',{'id':rows[0]['id'],'content':'tampered'})
 dest={'discord':'123456789012345678','telegram':'-100123','whatsapp':'46701234567','instagram':'987654'}[p]
 route=call(admin,route_model,'create',{'name':'Manual','route_key':'fixture-manual','mode':'manual','destination_provider':p,'destination_channel':dest,'enabled':True})
 assert route['destination_provider']==p
 draft=call(admin,outbound,'create',{'route_key':'fixture-manual','content':'Synthetic approved draft'});call(admin,outbound,'approve',{'id':draft['id']});denied(admin,outbound,'update',{'id':draft['id'],'content':'tampered'})
 print(p+': real signed native ingress, invalid/replay 401, one immutable message, existing connection ref, approved outbound and ACL passed')
print('All four native extension connector flows verified; no provider network call')
