"""Real OBOP HTTP integration in a synthetic localhost-only sandbox.

This script must never point to a real instance. See docs/CONNECTOR-MESSAGING.md.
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
message_ids={}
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
 rows=call(admin,msg,'list',{'filter':[{'field':'event_key','op':'eq','value':data['event_key']}]});assert len(rows)==1;message_ids[p]=rows[0]['id']
 denied(reader,msg,'update',{'id':rows[0]['id'],'content':'tampered'});denied(admin,msg,'update',{'id':rows[0]['id'],'content':'tampered'})
 dest={'discord':'123456789012345678','telegram':'-100123','whatsapp':'46701234567','instagram':'987654'}[p]
 route=call(admin,route_model,'create',{'name':'Manual','route_key':'fixture-manual','mode':'manual','destination_provider':p,'destination_channel':dest,'enabled':True})
 assert route['destination_provider']==p
 draft=call(admin,outbound,'create',{'route_key':'fixture-manual','content':'Synthetic approved draft'});call(admin,outbound,'approve',{'id':draft['id']});denied(admin,outbound,'update',{'id':draft['id'],'content':'tampered'})
 print(p+': real signed native ingress, invalid/replay 401, one immutable message, existing connection ref, approved outbound and ACL passed')
print('All four native extension connector flows verified; no provider network call')

if os.getenv("OBOP_FIXTURE_OBSERVABILITY")=="true":
    source=call(admin,"observation_source","create",{"title":"Synthetic connector aggregate"})
    sid=source["id"];write_key=call(admin,"observation","rotate",{"source":sid})["write_key"]
    # Exactly the Rust metric fixture, no identity, provider credentials or chat body.
    raw=json.dumps({"kind":"counter","name":"messaging.events","value":1,"tags":{"provider":"whatsapp","outcome":"delivered"}}).encode()
    endpoint=BASE+"/hooks/observe/"+sid
    with urllib.request.urlopen(urllib.request.Request(endpoint,data=raw,headers={"Content-Type":"application/json","Authorization":"Bearer "+write_key},method="POST"),timeout=10) as response:
        assert response.status==204
    try:
        urllib.request.urlopen(urllib.request.Request(endpoint,data=raw,headers={"Content-Type":"application/json"},method="POST"),timeout=10)
        raise AssertionError("Unauthenticated observation accepted")
    except urllib.error.HTTPError as error:
        assert error.code in (400,401,403),error.code
    result=call(admin,"observation","query",{"request":{"hours":24,"queries":[{"name":"messaging.events","aggregate":"sum","group":"tag:provider"}]}})
    assert "whatsapp" in json.dumps(result),result
    print("Native Observability: fixed aggregate counter accepted 204, unauthorized collection refused, dashboard query contains provider series")

if os.getenv("OBOP_FIXTURE_HANDOFF")=="true":
    import sqlite3,subprocess,shutil
    def meta(token):
        with urllib.request.urlopen(urllib.request.Request(BASE+"/api/meta",headers={"Authorization":"Bearer "+token}),timeout=10) as r:return json.loads(r.read())
    def available(doc,name,create=False):
        if isinstance(doc,list):return any(available(x,name,create) for x in doc)
        if isinstance(doc,dict):return (doc.get("name")==name and "can_create" in doc and (not create or doc["can_create"] is True)) or any(available(x,name,create) for x in doc.values())
        return False
    assert not available(meta(admin),"helpdesk_ticket",True),"Optional module was unexpectedly installed"
    missing,_=post("/api/helpdesk_ticket/create",{"subject":"Should not exist"},admin);assert missing in (400,403,404),missing
    # An explicit staff action creates one selected-message handoff, not an automatic inbox trigger.
    source=message_ids["discord"];model="discord_connector_handoff";receipt_model=model+"_receipt"
    draft=call(admin,model,"create",{"source_message":source,"target_module":"helpdesk","subject":"Synthetic approved support subject","summary":"Manually reviewed minimal context","priority":"normal"});denied(reader,model,"approve",{"id":draft["id"]});call(admin,model,"approve",{"id":draft["id"]})
    approved=call(admin,model,"get",{"id":draft["id"]});assert approved["state"]=="approved"
    denied(admin,model,"create",{"source_message":source,"target_module":"helpdesk","subject":"Duplicate"});denied(admin,model,"update",{"id":draft["id"],"summary":"Unapproved change"})
    # Install native Helpdesk separately as an explicit operator action, then verify permission.
    call(admin,"marketplace_listing","install",{"id":"helpdesk"})
    cli=os.getenv("OBOP_FIXTURE_CLI") or shutil.which("obop");subprocess.run([cli,"admin","create","fixture-helpdesk","--groups","helpdesk.agent","--db","sqlite://extensions.db"],input=PW+"\n",text=True,capture_output=True,check=True)
    helpdesk=login("fixture-helpdesk");assert available(meta(helpdesk),"helpdesk_ticket",True);assert not available(meta(reader),"helpdesk_ticket",True)
    payload={"subject":approved["subject"],"category":"question","priority":approved["priority"],"description":approved["summary"]}
    denied(reader,"helpdesk_ticket","create",payload)
    c=sqlite3.connect("native-handoff-fixture.db");c.execute("CREATE TABLE IF NOT EXISTS receipt(id TEXT PRIMARY KEY, digest TEXT, target_record TEXT,target_reference TEXT)")
    def handoff(target,record,create):
        stable=hashlib.sha256((source+":"+target).encode()).hexdigest();digest=hashlib.sha256(json.dumps(record,sort_keys=True).encode()).hexdigest()
        prior=c.execute("SELECT digest,target_record,target_reference FROM receipt WHERE id=?",(stable,)).fetchone()
        if prior:assert prior[0]==digest;return prior[1],prior[2],stable
        c.execute("INSERT INTO receipt(id,digest) VALUES(?,?)",(stable,digest));c.commit();target_record,target_reference=create();c.execute("UPDATE receipt SET target_record=?,target_reference=? WHERE id=?",(target_record,target_reference,stable));c.commit();return target_record,target_reference,stable
    def new_ticket():
        ticket=call(helpdesk,"helpdesk_ticket","create",payload);assert ticket["description"]=="Manually reviewed minimal context" and "Synthetic message" not in ticket["description"];return ticket["id"],ticket["number"]
    one=handoff("helpdesk",payload,new_ticket);two=handoff("helpdesk",payload,new_ticket);assert one==two
    tickets=call(helpdesk,"helpdesk_ticket","list",{"filter":[{"field":"subject","op":"eq","value":payload["subject"]}]});assert len(tickets)==1
    receipt_fields=["receipt_key","handoff_number","source_message","target_module","target_record","target_reference"]
    conn=call(admin,"connection","create",{"name":"Synthetic handoff receipt","provider":"webhook_in","config":json.dumps({"target_model":receipt_model,"mapping":""}),"credentials":json.dumps({"signing_secret":secret}),"field_allowlist":json.dumps({receipt_model:receipt_fields})});cid=conn["id"]
    call(admin,"consent","create",{"connection":cid,"purpose":"Synthetic receipt only","legal_basis":"contract"});call(admin,"connection","connect",{"id":cid})
    def receipt(target,linked,handoff_number):
        tid,tref,key=linked;row=dict(receipt_key=key,handoff_number=handoff_number,source_message=source,target_module=target,target_record=tid,target_reference=tref);raw=json.dumps(row).encode();headers=protocol.headers(secret,key,raw);status,answer=post("/hooks/in/"+cid,raw=raw,headers=headers)
        assert status==202 and answer.get("accepted")==1,(status,answer);assert post("/hooks/in/"+cid,raw=raw,headers=headers)[0]==401
        rows=call(admin,receipt_model,"list",{"filter":[{"field":"receipt_key","op":"eq","value":key}]});assert len(rows)==1 and rows[0]["target_record"]==tid
    receipt("helpdesk",one,approved["number"])
    print("Optional Helpdesk absent: clean refusal; separately installed: approved selected-message handoff, exactly one native ticket, no raw chat copy, durable native receipt verified")
    lead=call(admin,"lead","create",{"title":"Synthetic approved CRM lead"});lid=lead["id"]
    subprocess.run([cli,"admin","create","fixture-crm","--groups","crm.user","--db","sqlite://extensions.db"],input=PW+"\n",text=True,capture_output=True,check=True)
    crm=login("fixture-crm");assert available(meta(crm),"lead") and not available(meta(reader),"lead")
    denied(reader,"lead","get",{"id":lid})
    draft=call(admin,model,"create",{"source_message":source,"target_module":"crm","target_record":lid});call(admin,model,"approve",{"id":draft["id"]});approved=call(admin,model,"get",{"id":draft["id"]})
    def verify_lead():
        actual=call(crm,"lead","get",{"id":lid});assert actual["id"]==lid and actual["title"]==lead["title"];return lid,lid
    linked=handoff("crm",{"lead":lid},verify_lead);assert handoff("crm",{"lead":lid},verify_lead)==linked
    receipt("crm",linked,approved["number"]);assert call(admin,"lead","get",{"id":lid})["title"]==lead["title"]
    c.close();print("Optional CRM: scoped existing lead lookup and immutable native association receipt; no lead/customer creation or chat copy by handoff")

if os.getenv("OBOP_FIXTURE_PUBLIC_ROUTE")=="true":
    from http.server import BaseHTTPRequestHandler,ThreadingHTTPServer
    import threading
    received=[]
    class MockReceiver(BaseHTTPRequestHandler):
        def log_message(self,*args):pass
        def do_POST(self):
            raw=self.rfile.read(int(self.headers.get("Content-Length","0")));id=self.headers.get("webhook-id","");ts=self.headers.get("webhook-timestamp","")
            expected="v1,"+base64.b64encode(hmac.new(secret.encode(),id.encode()+b"."+ts.encode()+b"."+raw,hashlib.sha256).digest()).decode()
            if self.path!="/obop/out" or not hmac.compare_digest(self.headers.get("webhook-signature",""),expected):self.send_response(401);self.end_headers();return
            doc=json.loads(raw);assert doc["id"]==id;received.append(doc);self.send_response(200);self.end_headers();self.wfile.write(b"{}")
    server=ThreadingHTTPServer(("127.0.0.1",0),MockReceiver);threading.Thread(target=server.serve_forever,daemon=True).start()
    try:
        call(admin,"provider_policy","create",{"provider":"webhook_out","enabled":True,"users_may_use":True,"dpa_recorded":True})
        model="discord_connector_public_message";fields=["event_key","source_channel","origin","sender_name","content"]
        incoming=call(admin,"connection","create",{"name":"Synthetic public game staging","provider":"webhook_in","config":json.dumps({"target_model":model,"mapping":""}),"credentials":json.dumps({"signing_secret":secret}),"field_allowlist":json.dumps({model:fields})});cid=incoming["id"]
        call(admin,"consent","create",{"connection":cid,"purpose":"Synthetic public stage only","legal_basis":"contract"});call(admin,"connection","connect",{"id":cid})
        channel=call(admin,"discord_connector_channel","create",{"name":"Synthetic public game channel","channel_key":"fixture.game.public","connection_id":cid,"provider":"game","direction":"inbound","visibility":"public","allow_public_mirror":True,"enabled":True})
        route=call(admin,"discord_connector_route","create",{"name":"Synthetic mirror","route_key":"fixture-public","mode":"mirror","source_channel":channel["id"],"destination_provider":"discord","destination_channel":"123456789012345678","enabled":True});assert route["source_channel"]==channel["id"]
        native=call(admin,"connection","create",{"name":"Synthetic scoped egress","provider":"webhook_out","config":json.dumps({"url":f"http://127.0.0.1:{server.server_port}/obop/out","events":model+".create"}),"credentials":json.dumps({"signing_secret":secret}),"field_allowlist":json.dumps({model:fields}),"policy":json.dumps({"fields":{model+".sender_name":"allow",model+".content":"allow"}})})
        oid=native["id"];call(admin,"consent","create",{"connection":oid,"purpose":"Synthetic and explicit public route only","legal_basis":"contract"});call(admin,"connection","connect",{"id":oid})
        # Same shape and stable key as the Rust backend fixture, no sender ID or raw private data.
        scope="fixture.game";external="event-public-1";source=channel["id"]
        event_key=hashlib.sha256(json.dumps(["game",scope,source,external],separators=(",",":")).encode()).hexdigest()
        row=dict(event_key=event_key,source_channel=source,origin="game",sender_name="Pilot",content="Synthetic public event");raw=json.dumps(row).encode();headers=protocol.headers(secret,event_key,raw)
        status,answer=post("/hooks/in/"+cid,raw=raw,headers=headers);assert status==202 and answer.get("accepted")==1,(status,answer)
        assert post("/hooks/in/"+cid,raw=raw,headers=headers)[0]==401
        for _ in range(60):
            if received:break
            time.sleep(.25)
        assert len(received)==1,received
        event=received[0];assert event["model"]==model and event["type"]==model+".create";out=event["records"][0]
        for k,v in row.items():assert out[k]==v,(k,out)
        assert "sender_id" not in out and "external_event_id" not in out
        print("Actual native signed public game-stage ingress and scoped webhook egress -> local verified mock, exactly one event, no private fields or provider calls")
    finally:server.shutdown();server.server_close()
