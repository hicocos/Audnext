import assert from "node:assert/strict";
import test from "node:test";
import { ApiError } from "../src/lib/api.ts";
import { retryMediaRequest } from "../src/lib/mediaRequest.ts";

test("续播时，断流和两种浏览器超时最多重试一次", async () => {
  await Promise.all(
    [
      new TypeError("Failed to fetch"),
      new SyntaxError("Unexpected end of JSON input"),
      new DOMException("response headers", "TimeoutError"),
      new DOMException("response body", "AbortError"),
      new ApiError(502, "", "", 0),
    ].map(async (failure) => {
      let calls = 0;
      const value = await retryMediaRequest(async () => {
        if (++calls === 1) throw failure;
        return "ready";
      }, new AbortController().signal);
      assert.equal(value, "ready");
      assert.equal(calls, 2);
    }),
  );
  let calls = 0;
  await assert.rejects(
    retryMediaRequest(async () => {
      calls++;
      throw new TypeError("offline");
    }, new AbortController().signal),
    /offline/,
  );
  assert.equal(calls, 2);
});

test("取消选集、鉴权失败、限流和维护不应重发请求", async () => {
  for (const error of [
    new ApiError(401, "", "", 0),
    new ApiError(403, "", "", 0),
    new ApiError(409, "PLAYBACK_TARGET_CHANGED", "", 0),
    new ApiError(429, "", "", 3),
    new ApiError(503, "", "", 5),
    new ApiError(503, "SITE_MAINTENANCE", "", 0),
  ]) {
    let calls = 0;
    await assert.rejects(
      retryMediaRequest(async () => {
        calls++;
        throw error;
      }, new AbortController().signal),
      (failure) => failure === error,
    );
    assert.equal(calls, 1);
  }

  for (const cancel of ["before", "during", "backoff"]) {
    const controller = new AbortController();
    if (cancel === "before") controller.abort();
    let calls = 0;
    const result = retryMediaRequest(async () => {
      calls++;
      if (cancel === "during") controller.abort();
      throw new DOMException("body interrupted", "AbortError");
    }, controller.signal);
    if (cancel === "backoff") setTimeout(() => controller.abort(), 10);
    await assert.rejects(result, (error) => error === controller.signal.reason);
    assert.equal(calls, cancel === "before" ? 0 : 1);
  }
});
