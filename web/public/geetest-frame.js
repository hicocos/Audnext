// Runs only in the opaque-origin sandbox. The parent sends presentation options
// and public challenge parameters through a one-use channel, never form fields or API credentials.
if (window.parent !== window) {
  window.addEventListener("message", function start(event) {
    if (
      event.source !== window.parent ||
      event.origin !== location.origin ||
      event.data?.type !== "geetest" ||
      !event.ports[0]
    )
      return;
    window.removeEventListener("message", start);
    const port = event.ports[0];
    const send = (type, proof) => port.postMessage({ type, proof });
    const error = () => send("error");
    const { id, language, timeout, hideSuccess, outsideClose, riskType } = event.data;
    const script = document.createElement("script");
    script.src = "https://static.geetest.com/v4/gt4.js";
    script.onerror = error;
    script.onload = () => {
      try {
        window.initGeetest4(
          {
            captchaId: id,
            product: "bind",
            ...(riskType ? { riskType } : {}),
            protocol: "https://",
            ...(language !== "auto" ? { language } : {}),
            timeout,
            hideSuccess,
            mask: { outside: outsideClose },
            onError: error,
            offlineCb: error,
          },
          (captcha) => {
            captcha.onSuccess(() => {
              const result = captcha.getValidate();
              if (!result) return error();
              const { lot_number, captcha_output, pass_token, gen_time } = result;
              send("success", { lot_number, captcha_output, pass_token, gen_time: String(gen_time) });
            });
            captcha.onError(error);
            captcha.onClose(() => send("cancel"));
            captcha.onNextReady?.(() => send("challenge"));
            port.onmessage = ({ data }) => {
              if (data !== "show") return;
              port.onmessage = null;
              try {
                captcha.showCaptcha();
              } catch {
                error();
              }
            };
            captcha.onReady(() => send("ready"));
          },
        );
      } catch {
        error();
      }
    };
    document.head.append(script);
  });
}
