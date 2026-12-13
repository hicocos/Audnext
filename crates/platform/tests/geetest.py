"""Run after cargo build --locked. No outbound traffic or real GeeTest credentials."""
import hashlib
import hmac
import http.client
import json
from pathlib import Path
import secrets
import socket
import tempfile
import time
import urllib.error
import urllib.request
import uuid

from backend_support import BIN, FFMPEG, FFPROBE, cluster, process, run


def check(work, env, sql):
    api = BIN / "audiobook-api"
    for folder in ("covers", "tracks"):
        (work / "media" / folder).mkdir(parents=True)
    key = work / "install-key"
    key.write_text("Y2NjY2NjY2NjY2NjY2NjY2NjY2NjY2NjY2NjY2NjY2M")
    key.chmod(0o600)
    password = secrets.token_urlsafe(24)
    run(api, "bootstrap-user", "operator", "--operator", env=env, input=password)
    run(api, "bootstrap-user", "reader", env=env, input=password)
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    env.update(AB_PUBLIC_ORIGIN="https://localhost", AB_API_LISTEN=f"127.0.0.1:{port}",
               AB_INVITE_KEY_FILE=str(key), AB_FFMPEG=FFMPEG, AB_FFPROBE=FFPROBE,
               AB_MEDIA_DIR=str(work / "media"))

    def call(path, body=None, token=None, status=200, method=None, origin="https://localhost"):
        headers = {"Content-Type": "application/json", "Origin": origin,
                   "Idempotency-Key": str(uuid.uuid4())}
        if token:
            headers["Authorization"] = "Bearer " + token
        req = urllib.request.Request(f"http://127.0.0.1:{port}/api/v1" + path,
            data=json.dumps(body).encode() if body is not None else None, headers=headers, method=method)
        try:
            res = urllib.request.urlopen(req, timeout=9)
        except urllib.error.HTTPError as error:
            res = error
        with res:
            data = res.read()
            value = json.loads(data) if data else None
            assert res.status == status, (path, status, res.status, (value or {}).get("code"))
            return value

    def login(name):
        return dict(username=name, password=password, transport="bearer", device_name="local")

    path = "/admin/geetest"
    with process(api, env, work / "api.log") as child:
        for _ in range(100):
            assert child.poll() is None
            try:
                public = call("/site")
                break
            except urllib.error.URLError:
                time.sleep(.1)
        else:
            raise TimeoutError("API startup")
        assert "geetest" not in public
        operator = call("/auth/login", login("operator"))["access_token"]
        reader = call("/auth/login", login("reader"))["access_token"]
        other = call("/auth/login", login("reader"))["access_token"]
        call(path, status=401)
        call(path, token=reader, status=403)
        cfg = call(path, token=operator)
        assert not cfg["enabled"] and cfg.pop("key_available") and cfg.pop("provider") is None
        assert cfg["policy"]["scenes"]["checkin"] is None
        def save(data, status=200):
            result = call(path, data, operator, status, "PUT")
            if status == 200:
                assert result.pop("key_available")
                assert result.pop("provider") == {"captcha_id": "d"*32, "verified": True}
            return result
        call(path, cfg, reader, 403, "PUT")
        call(path, cfg, operator, 403, "PUT", "https://example.invalid")
        save(dict(cfg,enabled=True), 422)
        cfg["policy"]["scenes"].update(login="smart", join="slide", registration_code="invisible",
                                       invite="slide", recover="smart", avatar="slide", checkin="slide")
        save(dict(cfg, enabled=True), 422)
        save(cfg, 422)
        save(dict(cfg, profiles={}), 422)
        save(dict(cfg, policy=dict(cfg["policy"], login_after=10)), 422)
        invalid = dict(lot_number="fake", captcha_output="o", pass_token="p", gen_time="1600000000")
        credential = path + "/credential"
        candidate = dict(revision=cfg["revision"],captcha_id="d"*32,captcha_key="s"*32)
        call(credential, candidate, operator, 422)
        candidate["geetest"] = invalid
        call(credential, candidate, reader, 403)
        call(credential, dict(candidate,name="different"), operator, 422)
        call(credential, dict(candidate,verified=True), operator, 422)
        assert call(credential, candidate, operator, 403)["code"] == "GEETEST_FAILED"
        assert call(path, token=operator)["provider"] is None
        call("/geetest/challenge",dict(scene="login"),status=404)
        # Reproduce a legacy ciphertext in this disposable database. AES-GCM
        # nonce 0x05 * 12, smart slot, ID d * 32, key s * 32, install key c * 32.
        legacy = {"smart":dict(captcha_id="d"*32,
            sealed="BQUFBQUFBQUFBQUFpd3IZdUI-ycy_0DXdkWuidxBDb4v7mZqa8vuOtZM6_HIxif40_vC6iStkcipALbP")}
        sql(f"UPDATE geetest_settings SET profiles='{json.dumps(legacy)}'::jsonb")
        assert call(path, token=operator)["provider"] == {"captcha_id":"d"*32,"verified":False}
        save(cfg,422)
        call(path+"/challenge",dict(revision=cfg["revision"], mode="slide"),operator,422)
        del candidate["captcha_key"]
        call(credential, dict(candidate,captcha_id="a"*32), operator,422)
        assert call(credential, candidate, operator,403)["code"] == "GEETEST_FAILED"
        assert json.loads(sql("SELECT profiles FROM geetest_settings")) == legacy
        # Simulate the boundary following a successful vendor result.
        sql("""UPDATE geetest_settings SET profiles=jsonb_set(profiles,'{smart,verified}','true')""")
        saved = save(cfg)
        save(cfg, 409)
        call(credential,candidate,operator,409)
        assert "geetest" not in call("/site")
        view = call(path,token=operator)
        assert "captcha_key" not in str(view) and "sealed" not in str(view)
        sealed = sql("SELECT profiles FROM geetest_settings")
        audit = sql("SELECT details FROM account_events WHERE action='geetest_settings_updated'")
        assert audit and "s"*32 not in sealed+audit
        print("✓ operator-only settings, fixed provider, mandatory verification, key retention, disabled defaults")
        trial = dict(revision=saved["revision"],mode="slide",geetest=invalid)
        call(path+"/test",trial,reader,403)
        assert call(path+"/test",trial,operator,403)["code"] == "GEETEST_FAILED"
        info = dict(revision=saved["revision"],mode="slide")
        call(path+"/challenge",info,reader,403)
        assert call(path+"/challenge",info,operator)["risk_type"].startswith("slide|")
        active = save(dict(saved, enabled=True))
        site = call("/site")["geetest"]
        assert "sealed" not in str(site) and "captcha_key" not in str(site)
        call("/geetest/challenge", dict(scene="login",mode="invisible"),status=422)
        for scene, mode in active["policy"]["scenes"].items():
            assert site["scenes"][scene]["captcha_id"] == "d"*32
            assert site["scenes"][scene]["mode"] == mode
            params = call("/geetest/challenge",dict(scene=scene))
            assert params["mode"] == mode and params["captcha_id"] == "d"*32
            if mode == "smart":
                assert params["risk_type"] is None
            else:
                message, signature = params["risk_type"].rsplit("|",1)
                assert message.startswith("slide|" if mode=="slide" else "ai|")
                assert signature == hmac.new(b"s"*32,message.encode(),"sha256").hexdigest()
        assert call("/auth/login",login("operator"))["access_token"]
        assert call("/auth/login",dict(login("operator"),transport="web"))["user_id"]
        wrong = dict(login("operator"),password="wrong password")
        assert call("/auth/login",wrong,status=403)["code"] == "GEETEST_REQUIRED"
        assert call("/auth/login",login("unknown"),status=403)["code"] == "GEETEST_REQUIRED"
        call("/auth/login",dict(login("reader"),administrator=True),status=422)
        assert call("/auth/recover",dict(username="operator",password=password,code="m"*43),status=403)["code"]=="GEETEST_REQUIRED"
        print("✓ three methods on one ID, server-selected HMACs, admin login, no exemption with name alone")
        code = "ABCD23456EFG"
        web_signup = dict(username="newuser",password=password,web_device_name="Browser")
        call("/auth/join",web_signup,status=403,origin="https://example.invalid")
        call("/auth/join",dict(web_signup,web_device_name=""),status=422)
        call("/auth/join",dict(web_signup,web_device_name="x"*129),status=422)
        call("/auth/join",dict(web_signup,device_id=str(uuid.uuid4())),status=422)
        call("/auth/join",dict(web_signup,transport="bearer"),status=422)
        for route, data in [
            ("login", login("reader")), ("login", dict(login("reader"),transport="web")),
            ("recover", dict(username="reader",password=password,code="m"*43)),
            ("join", dict(username="newuser",password=password,invite=code)),
            ("join", dict(web_signup,invite=code)),
            ("registration-code", dict(email="reader@example.com",invite=code)),
            ("invite", dict(invite=code)),
            ("membership-points", dict(username="reader",password=password)),
            ("renew-membership", dict(username="reader", password=password, days=30, max_points=2))
        ]:
            assert call("/auth/"+route, data, status=403)["code"] == "GEETEST_REQUIRED"
            assert call("/auth/"+route, dict(data, geetest=invalid), status=403)["code"] == "GEETEST_FAILED"
        assert sql("SELECT count(*) FROM users WHERE username='newuser'") == "0"
        assert sql("SELECT count(*) FROM registration_codes") == "0"
        assert sql("SELECT count(*) FROM geetest_receipts") == "0"
        assert sql("SELECT profiles FROM geetest_settings") == sealed
        wallet = "/me/membership-points"
        claim = wallet + "/claim"
        sql("UPDATE site_rules SET points_enabled=true,checkin_points=3,listen_points=5")
        today = call(wallet, token=reader)["progress"]["day"]
        checkin = dict(task="checkin", day=today)
        call(claim, checkin, status=401)
        assert call(claim, checkin, reader, 403)["code"] == "GEETEST_REQUIRED"
        assert call(claim, dict(checkin, geetest=invalid), reader, 403)["code"] == "GEETEST_FAILED"
        assert not call(wallet, token=reader)["progress"]["checked_in"]
        assert call(claim, dict(task="listening", day=today), reader, 409)["code"] == "LISTENING_GOAL_NOT_MET"
        print("✓ check-in requires a valid proof before awarding points, listening is independent")
        # No client should have to send any image bytes before a rejection.
        avatar = "/me/avatar"
        authorize = avatar + "/authorize"
        call(authorize, {}, status=401)
        assert call(authorize, {}, reader, 403)["code"] == "GEETEST_REQUIRED"
        assert call(authorize, {"geetest":invalid}, reader, 403)["code"] == "GEETEST_FAILED"
        def upload(auth, expected, ticket=None, image=None):
            conn = http.client.HTTPConnection("127.0.0.1", port, timeout=2)
            try:
                conn.putrequest("PUT", "/api/v1"+avatar)
                conn.putheader("Authorization","Bearer "+auth)
                conn.putheader("Content-Type","image/jpeg")
                conn.putheader("Content-Length", str(len(image) if image else 50000))
                if ticket:
                    conn.putheader("X-Avatar-Upload",ticket)
                conn.endheaders(image)
                with conn.getresponse() as res:
                    assert res.status==expected, (res.status,expected)
                    res.read()
            finally:
                conn.close()

        upload(reader,403)
        upload(reader,403,secrets.token_urlsafe(32))
        assert sql("SELECT count(*) FROM account_avatars")=="0"

        # Exercise the actual receipt SQL in the disposable cluster as the API role.
        # Simulate the boundary immediately after a positive vendor verdict.
        query=(Path(__file__).parents[1]/"queries/geetest_receipt.sql").read_text()
        user, family = sql(f"""SELECT d.user_id, c.family_id FROM credentials c
            JOIN credential_families f USING(family_id) JOIN devices d USING(device_id)
            WHERE c.access_hash=decode('{hashlib.sha256(reader.encode()).hexdigest()}','hex')""").split("|")
        revision=active["revision"]
        def grant():
            token=secrets.token_urlsafe(32)
            digest=hashlib.sha256(f"avatar:{user}:{family}:{revision}:{token}".encode()).hexdigest()
            lot=secrets.token_hex(32)
            sql(f"""PREPARE claim(bytea,bigint,bytea) AS {query};
                EXECUTE claim(decode('{lot}','hex'),{revision},decode('{digest}','hex'));
                EXECUTE claim(decode('{lot}','hex'),{revision},NULL);""", "-U","ab_api")
            assert sql(f"SELECT count(*) FROM geetest_receipts WHERE upload_hash=decode('{digest}','hex')")=="1"
            return token
        one = grant()
        upload(other,403,one)
        upload(reader,422,one,b"not a jpeg")
        upload(reader,403,one)
        expired=grant()
        sql("UPDATE geetest_receipts SET upload_until=now()-interval '1 second'")
        upload(reader,403,expired)
        original=work / "sample.jpg"
        run(FFMPEG, "-v","error","-f","lavfi","-i","color=size=256x256:color=teal",
            "-frames:v","1","-threads","1", original)
        assert call(authorize, {}, operator) == {"upload_token":None}
        upload(operator,200,image=original.read_bytes())
        call(avatar,token=operator,status=204,method="DELETE")
        valid=grant()
        upload(reader,200,valid,original.read_bytes())
        upload(reader,403,valid)
        assert sql("SELECT count(*) FROM account_avatars")=="1"
        call(avatar,token=reader,status=204,method="DELETE")
        stale=grant()
        limited = save(dict(active, policy=dict(active["policy"], login_after=1,
            scenes=dict(active["policy"]["scenes"], checkin=None))))
        assert "checkin" not in call("/site")["geetest"]["scenes"]
        assert call(claim, checkin, reader)["balance"] == 3
        upload(reader,403,stale)
        print("✓ avatar authorization before body, expired/reused/cross-session permits, JPEG upload and reset")
        sql("DELETE FROM auth_budgets")
        assert call("/auth/login",login("reader"))["access_token"]
        assert call("/auth/login",login("reader"),status=403)["code"] == "GEETEST_REQUIRED"
        # A caller cannot turn a skipped join check into a web session by
        # supplying a device label and an unchecked proof.
        login_only = save(dict(limited, policy=dict(limited["policy"], login_after=0,
            scenes=dict(limited["policy"]["scenes"],join=None))))
        previous = sql("SELECT registration FROM site_rules")
        sql("UPDATE site_rules SET registration='open'")
        created = call("/auth/join",dict(web_signup,geetest=invalid),status=201)
        assert set(created) == {"user_id"}
        assert sql(f"SELECT count(*) FROM devices WHERE user_id='{created['user_id']}'") == "0"
        assert call("/auth/login",login("newuser"),status=403)["code"] == "GEETEST_REQUIRED"
        sql(f"UPDATE site_rules SET registration='{previous}'")
        print("✓ unverified signup cannot request a session when login is protected")
        disabled = save(dict(login_only, enabled=False))
        assert call("/site") == public
        assert call(authorize, {},reader) == {"upload_token":None}
        upload(reader,200,image=original.read_bytes())
        assert call("/auth/login",login("operator"))["access_token"]
        reset=secrets.token_urlsafe(32)
        digest=hashlib.sha256(reset.encode()).hexdigest()
        sql(f"""INSERT INTO account_tokens(token_hash,user_id,purpose,expires_at)
             SELECT decode('{digest}', 'hex'),user_id,'password',now()+interval '10 minutes'
             FROM users WHERE username='operator'""")
        active=save(dict(disabled,enabled=True))
        call("/auth/recover",dict(username="operator",code=reset,password=password),status=204)
        operator=call("/auth/login",login("operator"))["access_token"]
        removed=call(credential,dict(revision=active["revision"]),operator,200,"DELETE")
        assert removed["provider"] is None and not removed["enabled"]
        assert not any(removed["policy"]["scenes"].values())
        assert "geetest" not in call("/site")
        print("✓ valid administrator recovery, administrator avatar exemption, protected readers")
        print("✓ all scenes, bearer and web login, expired proof, rate trigger, emergency disable and clearing")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="audnext-geetest-db-") as temp:
        with cluster(Path(temp)) as (env, sql):
            check(Path(temp), env, sql)
