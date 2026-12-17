"""Audnext 原生 App 联调示例。Python 3.11+，只使用标准库。"""
import argparse
import getpass
import hashlib
import http.client
import json
import ssl
import sys
import time
import uuid
from urllib.parse import urlencode, urlsplit

API = "/api/v1"
SESSIONS = API + "/playback/sessions"
BATCHES = API + "/sync/batches"


def encode(value):
    # 同步事件只含字符串、整数与 null。与服务端的紧凑、键排序 JSON 一致。
    return json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":")).encode()


class Endpoint:
    def __init__(self, origin, ca=None, cert=None, key=None):
        url = urlsplit(origin)
        if (url.scheme != "https" or not url.hostname or url.username is not None
                or url.path not in ("", "/") or url.query or url.fragment):
            raise ValueError("请提供 HTTPS 源地址，不要带账号、API 路径、查询串或片段")
        self.host, self.port = url.hostname, url.port or 443
        self.context = ssl.create_default_context(cafile=ca)
        if cert:
            self.context.load_cert_chain(cert, key)

    def request(self, path, token=None, *, body=None, post=False, key=None, sample=None):
        # 固定目标主机，不跟随重定向，不把令牌或客户端证书转发给第三方。
        if not path.startswith(API + "/"):
            raise ValueError("预期站点内的 /api/v1/ 路径")
        headers = {}
        if token:
            headers["Authorization"] = f"Bearer {token}"
        if key:
            headers["Idempotency-Key"] = str(key)
        if body is not None:
            headers["Content-Type"] = "application/json"
        if sample:
            headers["Range"] = "bytes=0-1023"
        method = "POST" if post or body is not None else "GET"
        conn = http.client.HTTPSConnection(self.host, self.port, context=self.context, timeout=15)
        try:
            conn.request(method, path, None if body is None else encode(body), headers)
            with conn.getresponse() as r:
                if not 200 <= r.status < 300:
                    code = r.getheader("X-Error-Code", "检查入口和证书")
                    rid = r.getheader("X-Request-ID", "-")
                    # 网关错误无法证明上游写入是否完成。交给调用方按原标识核对。
                    error = OSError if r.status >= 500 else RuntimeError
                    raise error(f"{method} {path} → {r.status} {code} (request_id={rid})")
                if sample:
                    if r.status != 206:
                        raise RuntimeError("未收到 206 部分响应，停止读取")
                    data = r.read(1025)
                    total = sample["length_bytes"]
                    expected = min(total, 1024)
                    if (len(data) != expected or r.getheader("ETag") != sample["etag"]
                            or r.getheader("Content-Range") != f"bytes 0-{expected - 1}/{total}"):
                        raise RuntimeError("音频版本或字节范围与播放描述不符")
                    print("音频可读", r.status, r.getheader("Content-Range"))
                    return
                data = r.read()
                return json.loads(data) if data else None
        finally:
            conn.close()


def sync_pause(site, token, session):
    # 仅供测试账号显式验证。真实播放器应先把批次持久化，确认回执后再出队。
    event = {k: session[k] for k in ("session_id", "device_id", "item_id", "media_version_id")}
    event.update(event_id=str(uuid.uuid4()), sequence=1, client_at=None,
                 action="pause", position=session["start_position"])
    batch = dict(batch_id=str(uuid.uuid4()), branch_id=session["branch_id"],
                 base_revision=session["initial_base_revision"], events=[event])
    print("待确认批次", batch["batch_id"])
    try:
        receipt = site.request(BATCHES, token, body=batch)
    except (OSError, http.client.HTTPException):
        receipt = site.request(BATCHES + "/" + batch["batch_id"], token)
    if (receipt["durable"] is not True or receipt["batch_id"] != batch["batch_id"]
            or receipt["branch_id"] != batch["branch_id"] or receipt["event_ids"] != [event["event_id"]]
            or receipt["base_revision"] != batch["base_revision"] or receipt["accepted_through_sequence"] != 1
            or receipt["request_sha256"] != hashlib.sha256(encode(batch)).hexdigest()):
        raise RuntimeError("回执与提交的批次不一致")
    print("同步结果", receipt["outcome"], "下一基线", receipt["next_base_revision"])
    if receipt["outcome"] == "conflict_pending":
        print("请由读者处理进度冲突", receipt["conflict_id"])


def check_playback(site, app, auth, item_id, sync):
    token = auth["access_token"]
    book = app.request(f"{API}/items/{item_id}", token)
    if not book["permissions"]["play"] or book["availability"] != "available":
        raise RuntimeError("此入口不可播放，请检查播放授权、媒体策略和书目可用性")
    command = dict(device_id=auth["device"]["device_id"], item_id=str(item_id),
                   preference="auto", capabilities=dict(hls=False, formats=[
                       dict(container="mp3", codec="mp3"), dict(container="mp4", codec="aac")]))
    key = uuid.uuid4()
    try:
        desc = app.request(SESSIONS, token, body=command, key=key)
    except (OSError, http.client.HTTPException):
        # 未取得会话 ID 时，用原键和原文撤销这次创建，避免占用播放名额。
        app.request(SESSIONS + "/cancel-creation", token, body=command, key=key)
        raise
    session = desc["session"]
    path = SESSIONS + "/" + session["session_id"]
    try:
        query = urlencode({"target_id": desc["target_id"]})
        deadline = time.monotonic() + 120
        while desc["state"] == "preparing":
            delay = desc["retry_after_seconds"]
            if time.monotonic() + delay > deadline:
                raise TimeoutError("等待媒体准备超过示例的 120 秒预算")
            time.sleep(delay)
            desc = app.request(path + "/playback?" + query, token)
        target = desc["position"]["track_id"]
        resource = next((r for r in desc["resources"] if r["track_id"] == target), None)
        if not resource:
            raise RuntimeError("播放描述中找不到起播位置对应的音轨")
        print("播放模式", desc["mode"], "整书起点（毫秒）", desc["position"]["book_ms"])
        app.request(resource["url"], token, sample=resource)
        if sync:
            sync_pause(site, token, session)
    finally:
        app.request(path + "/close", token, post=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("origin", help="站点 HTTPS 源地址")
    parser.add_argument("username")
    parser.add_argument("--device-id", type=uuid.UUID, help="复用上次登录返回的设备号")
    parser.add_argument("--ca", help="自签名站点的可信服务端 CA 文件")
    parser.add_argument("--app-origin", help="独立的 App HTTPS 源地址")
    parser.add_argument("--cert", help="设备证书链 PEM")
    parser.add_argument("--key", help="设备私钥 PEM")
    parser.add_argument("--item-id", type=uuid.UUID, help="对指定书目创建会话并读取至多 1024 字节")
    parser.add_argument("--sync", action="store_true", help="在会话起点提交一次暂停事件，会写入进度")
    args = parser.parse_args()
    play = [args.app_origin, args.cert, args.key, args.item_id]
    if (any(play) or args.sync) and not all(play):
        parser.error("播放检查须同时提供 --app-origin、--cert、--key 和 --item-id")
    site = Endpoint(args.origin, args.ca)
    if args.item_id:
        app = Endpoint(args.app_origin, args.ca, args.cert, args.key)
        if app.host != site.host or app.port == site.port:
            parser.error("本示例使用同一 HTTPS 主机的独立 App 端口")
    rules = site.request(API + "/site")
    print("站点", rules["name"], "维护中" if rules["maintenance"] else "可连接")
    if rules["maintenance"]:
        return
    login = dict(username=args.username, password=getpass.getpass("密码（不回显） "), transport="bearer",
                 device_name="Audnext App 示例")
    if args.device_id:
        login["device_id"] = str(args.device_id)
    auth = site.request(API + "/auth/login", body=login)
    del login
    try:
        print("下次登录可复用 --device-id", auth["device"]["device_id"])
        # 为演示主动轮换一次。正式客户端按 access_expires_at 刷新，同一时刻只发一次。
        auth = site.request(API + "/auth/refresh", body={"refresh_token": auth["refresh_token"]})
        token = auth["access_token"]
        if args.item_id:
            check_playback(site, app, auth, args.item_id, args.sync)
        else:
            libraries = site.request(API + "/libraries?limit=20", token)
            for library in libraries["items"]:
                print("书库", library["name"], library["library_id"])
            page = site.request(API + "/items?cards=true&has_audio=true&limit=20", token)
            for book in page["items"]:
                print(book["item_id"], book["title"], book["availability"])
            if not page["items"]:
                print("未找到含音轨的可见书目，请核对授权和扫描结果")
    finally:
        site.request(API + "/auth/logout", auth["access_token"], post=True)


if __name__ == "__main__":
    try:
        main()
    except (RuntimeError, ValueError, OSError, http.client.HTTPException) as error:
        sys.exit(str(error))
