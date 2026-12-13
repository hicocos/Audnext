export function SkipNav() {
  return (
    <button
      className="skip-nav"
      type="button"
      onClick={() => {
        const main = document.querySelector("main");
        main?.focus({ preventScroll: true });
        main?.scrollIntoView({ block: "start" });
      }}
    >
      跳到主要内容
    </button>
  );
}
