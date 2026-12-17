import catalogExample from "../../../../docs/plugins/catalog-export.abplugin.json?url";
import { useEffect, useRef, useState } from "react";
import { Check, ClipboardPaste, Download, Eye, EyeOff, FileUp, Link2, Upload, X } from "lucide-react";
import { GlassButton, GlassInput, GlassModal, GlassTabs, GlassTextarea } from "@/components/glass";
import { useApp } from "@/contexts/AppContext";
import { ApiError, describeError } from "@/lib/api";
import {
  checkLocalManifest,
  normalizeHash,
  packageLimit,
  packagePath,
  parsePluginLink,
  privateLinkSummary,
  readPluginFile,
  verifyLocal,
  verifyRaw,
} from "@/lib/pluginLoader";
import type { InstalledPlugin, PluginInspection } from "@/lib/types";
import { InstallFinished, PluginReview, type Review } from "./PluginReview";

export interface PluginSource {
  mode: "file" | "link";
  expectedId?: string;
}

function issue(error: unknown) {
  if (error instanceof ApiError) {
    if (error.status === 413) return packageLimit + " 压缩包偏大时，可解压后单独上传插件清单。";
    if (error.code === "PLUGIN_SOURCE_REDIRECT")
      return "该链接会跳转。请填写最终文件的 HTTPS 地址，或下载后从本地上传。";
    if (error.code === "PLUGIN_SOURCE_TIMEOUT") return "读取超时，请重试或从本地上传。";
    if (error.code === "PLUGIN_SOURCE_BUSY") return "其他插件正在读取中，请稍后重试。";
  }
  return describeError(error);
}

interface Props {
  source: PluginSource;
  listener: boolean;
  close: () => void;
  onInstalled: (row: InstalledPlugin) => void;
  onOpen: (row: InstalledPlugin, guide: boolean) => void;
}

export function PluginInstaller({ source, listener, close, onInstalled, onOpen }: Props) {
  const { accountRequest, syncSite } = useApp();
  const [mode, setMode] = useState(source.mode);
  const [link, setLink] = useState("");
  const [mask, setMask] = useState(true);
  const [pasted, setPasted] = useState("");
  const [hash, setHash] = useState("");
  const [hover, setHover] = useState(false);
  const [checking, setChecking] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const [retry, setRetry] = useState(false);
  const [accepted, setAccepted] = useState(false);
  const [allowExpansion, setAllowExpansion] = useState(false);
  const [preview, setPreview] = useState<Review>();
  const [finished, setFinished] = useState<InstalledPlugin>();
  const current = useRef<AbortController | undefined>(undefined);
  const linkInput = useRef<HTMLDivElement>(null);
  const feedback = useRef<HTMLParagraphElement>(null);
  const step = finished ? 2 : preview ? 1 : 0;
  const stepHeader = useRef<HTMLOListElement>(null);
  const canUpdate = preview?.action === "update";
  const unconfirmed =
    (!!preview?.needs_confirmation && !accepted) || (!!preview?.expansion && !allowExpansion);
  const completeAction = canUpdate ? "更新" : "安装";
  const inspectable = !checking && !saving && !preview;
  const summary = privateLinkSummary(link);
  const masked = !!summary && mask;
  useEffect(() => {
    // Missing the drop zone must never navigate away from the console.
    const preventFileNavigation = (event: DragEvent) => {
      if (event.dataTransfer?.types.includes("Files")) event.preventDefault();
    };
    window.addEventListener("dragover", preventFileNavigation);
    window.addEventListener("drop", preventFileNavigation);
    return () => {
      current.current?.abort();
      window.removeEventListener("dragover", preventFileNavigation);
      window.removeEventListener("drop", preventFileNavigation);
    };
  }, []);
  useEffect(() => {
    if (error) feedback.current?.scrollIntoView({ block: "nearest" });
  }, [error]);
  useEffect(() => {
    const body = stepHeader.current?.closest(".glass-scroll");
    if (body) body.scrollTop = 0;
    if (step) stepHeader.current?.focus({ preventScroll: true });
  }, [step]);

  function cancelCheck() {
    current.current?.abort();
    current.current = undefined;
    setChecking(false);
    setError("");
  }

  function changeSource(next: PluginSource["mode"]) {
    cancelCheck();
    setMode(next);
    setHover(false);
    setLink("");
    setMask(true);
    setPasted("");
    setHash("");
    setAccepted(false);
    setAllowExpansion(false);
    setRetry(false);
    setPreview(undefined);
  }

  function editLink(value: string, hide: boolean) {
    // A pending clipboard permission prompt may resolve long after typing.
    if (!checking && current.current) {
      current.current.abort();
      current.current = undefined;
    }
    setLink(value);
    setMask(hide);
    setError("");
  }

  async function pasteLink() {
    if (!inspectable || current.current) return;
    const controller = new AbortController();
    current.current = controller;
    try {
      const result = (await navigator.clipboard.readText()).trim();
      if (controller.signal.aborted) return;
      if (!result || !/^https:\/\//i.test(result) || result.length > 4096) {
        setError("剪贴板中没有可用的 HTTPS 直链。");
      } else {
        setLink(result);
        setMask(true);
        setError("");
      }
    } catch {
      if (!controller.signal.aborted) setError("浏览器未允许读取剪贴板，请在输入框内粘贴。");
    } finally {
      if (current.current === controller) {
        current.current = undefined;
        linkInput.current?.querySelector("input")?.focus();
      }
    }
  }

  async function inspect(file?: File) {
    if (current.current || !inspectable) return;
    const controller = new AbortController();
    current.current = controller;
    const { signal } = controller;
    setChecking(true);
    setError("");
    try {
      const pin =
        mode === "link"
          ? link
              .trim()
              .match(/#sha256=([a-fA-F0-9]{64})$/)?.[1]
              .toLowerCase()
          : undefined;
      const sha256 = normalizeHash(hash) ?? pin;
      const digest = sha256 ? { sha256 } : {};
      let result: Review;
      if (mode === "link") {
        const { url, host } = parsePluginLink(link, sha256);
        const data = await accountRequest<Review>(
          packagePath + "/inspect/link",
          "POST",
          { url, ...digest },
          undefined,
          signal,
        );
        result = { ...data, source: host };
      } else {
        const input = file ? await readPluginFile(file, sha256) : { package: pasted };
        if ("package" in input) {
          checkLocalManifest(input.package);
          if (!file && sha256) await verifyLocal(new TextEncoder().encode(input.package), sha256);
        }
        if (signal.aborted) return;
        const data = await accountRequest<PluginInspection & { raw?: string }>(
          packagePath + "/inspect",
          "POST",
          { ...input, ...digest },
          undefined,
          signal,
        );
        result = {
          ...data,
          raw: "package" in input ? input.package : (data.raw ?? ""),
          source: file?.name || "粘贴的 JSON",
        };
      }
      if (signal.aborted) return;
      if (source.expectedId && result.package.id !== source.expectedId)
        throw new Error("插件 ID 与当前安装的插件不一致，请检查来源。");
      if (!result.raw) throw new Error("无法获取清单内容，请重新选择文件。");
      if (sha256 && (!result.verified_digest || result.file_digest !== sha256))
        throw new Error("无法核对提供的文件摘要，请重新检查。");
      await verifyRaw(result.raw, result.package.digest);
      if (signal.aborted) return;
      setLink("");
      setPasted("");
      setHash("");
      setPreview(result);
    } catch (e) {
      if (!signal.aborted) setError(issue(e));
    } finally {
      if (current.current === controller) {
        current.current = undefined;
        setChecking(false);
      }
    }
  }

  function files(list: FileList) {
    if (list.length !== 1) {
      setError("每次只检查一个文件。请选择一份插件 JSON 或 ZIP。");
    } else void inspect(list[0]);
  }

  function completed(row: InstalledPlugin) {
    if (row.enabled && row.media) syncSite({});
    onInstalled(row);
    setFinished(row);
  }

  // Reconcile uncertain writes and concurrent changes with the same bytes.
  // The original signed URL has already been discarded.
  async function recheck() {
    if (!preview || saving) return;
    setSaving(true);
    setError("");
    setAccepted(false);
    setAllowExpansion(false);
    try {
      const data = await accountRequest<PluginInspection>(packagePath + "/inspect", "POST", {
        package: preview.raw,
      });
      if (data.installed?.digest === preview.package.digest) {
        completed(data.installed);
        return;
      }
      setPreview({
        ...preview,
        installed: data.installed,
        action: data.action,
        needs_confirmation: data.needs_confirmation,
        expansion: data.expansion,
      });
      setRetry(false);
    } catch (e) {
      setError(issue(e));
    } finally {
      setSaving(false);
    }
  }

  async function install() {
    if (!preview || saving || retry || unconfirmed) return;
    setSaving(true);
    setError("");
    try {
      const row = await accountRequest<InstalledPlugin>(packagePath, "POST", {
        package: preview.raw,
        digest: preview.package.digest,
        expected_revision: preview.installed?.revision ?? null,
        ...(preview.needs_confirmation && accepted ? { confirm_access_risk: true } : {}),
        ...(preview.expansion && allowExpansion ? { confirm_expansion: true } : {}),
      });
      completed(row);
    } catch (e) {
      setError(issue(e));
      setRetry(!(e instanceof ApiError) || e.status === 409 || e.status >= 500);
    } finally {
      setSaving(false);
    }
  }

  return (
    <GlassModal
      open
      onClose={() => {
        if (!saving) {
          cancelCheck();
          close();
        }
      }}
      title={
        finished
          ? completeAction + "完成"
          : preview
            ? "核对插件包"
            : source.expectedId
              ? "更新插件"
              : "加载外部插件"
      }
      className="plugin-installer"
      footer={
        finished ? (
          <>
            <GlassButton onClick={close}>完成</GlassButton>
            {finished.media && !finished.media.playback.includes("web") && (
              <GlassButton variant="tinted" onClick={() => onOpen(finished, true)}>
                配置网页引导
              </GlassButton>
            )}
            {(!finished.media || finished.media.playback.includes("web")) && (
              <GlassButton variant="tinted" onClick={() => onOpen(finished, false)}>
                查看插件
              </GlassButton>
            )}
          </>
        ) : (
          preview && (
            <>
              <GlassButton variant="subtle" disabled={saving} onClick={() => changeSource(mode)}>
                重新选择
              </GlassButton>
              {retry ? (
                <GlassButton
                  variant="tinted"
                  loading={saving}
                  pendingLabel="检查中"
                  onClick={() => void recheck()}
                >
                  重新核对状态
                </GlassButton>
              ) : preview.action === "install" || canUpdate ? (
                <GlassButton
                  variant="tinted"
                  loading={saving}
                  pendingLabel="保存中"
                  disabled={unconfirmed}
                  onClick={() => void install()}
                >
                  {"确认" + completeAction}
                </GlassButton>
              ) : (
                preview.installed && (
                  <GlassButton
                    variant="tinted"
                    onClick={() => preview.installed && onOpen(preview.installed, false)}
                  >
                    查看已安装插件
                  </GlassButton>
                )
              )}
            </>
          )
        )
      }
    >
      <div className="space-y-4 text-sm [overflow-wrap:anywhere]">
        <ol className="plugin-steps" ref={stepHeader} tabIndex={-1} aria-label="安装进度">
          {["选择来源", "核对权限", "完成"].map((label, i) => (
            <li key={label} aria-current={step === i ? "step" : undefined} data-done={i < step}>
              <span>{i < step ? <Check size={13} aria-hidden="true" /> : i + 1}</span>
              {label}
            </li>
          ))}
        </ol>
        {finished ? (
          <InstallFinished plugin={finished} update={canUpdate} />
        ) : preview ? (
          <PluginReview
            preview={preview}
            listener={listener}
            saving={saving}
            accepted={accepted}
            setAccepted={setAccepted}
            allowExpansion={allowExpansion}
            setAllowExpansion={setAllowExpansion}
          />
        ) : (
          <>
            <GlassTabs
              value={mode}
              ariaLabel="插件来源"
              className="w-full"
              onChange={(next) => {
                if (next !== mode) changeSource(next);
              }}
              items={[
                { value: "link", icon: <Link2 size={16} aria-hidden="true" />, label: "直链加载" },
                { value: "file", icon: <Upload size={15} aria-hidden="true" />, label: "本地上传" },
              ]}
            />
            {source.expectedId && (
              <p className="text-xs text-[var(--ink-secondary)]">
                正在更新 <code>{source.expectedId}</code>，请提供同一插件的更高版本。
              </p>
            )}
            <form
              className="space-y-4"
              onSubmit={(event) => {
                event.preventDefault();
                if (mode === "link" ? link.trim() : pasted.trim()) void inspect();
              }}
            >
              {mode === "link" ? (
                <div ref={linkInput} className="plugin-url">
                  <GlassInput
                    label="插件直链"
                    inputMode="url"
                    autoComplete="off"
                    spellCheck={false}
                    autoCapitalize="none"
                    value={masked ? summary : link}
                    disabled={checking}
                    readOnly={masked}
                    onBlur={(e) => {
                      if (!(
                        e.relatedTarget instanceof Element && e.relatedTarget.hasAttribute("data-reveal-link")
                      ))
                        setMask(true);
                    }}
                    onKeyDown={(e) => {
                      if (masked && (e.key === "Backspace" || e.key === "Delete")) editLink("", true);
                    }}
                    onPaste={(e) => {
                      if (!masked) return;
                      e.preventDefault();
                      editLink(e.clipboardData.getData("text/plain").trim(), true);
                    }}
                    onChange={(e) =>
                      editLink(
                        e.target.value,
                        e.target.value.length > link.length + 8 ||
                          (e.nativeEvent as InputEvent).inputType === "insertFromPaste",
                      )
                    }
                    placeholder="https://example.org/plugin.abplugin.json"
                    hint={
                      masked
                        ? "已隐藏路径和参数。检查时使用完整链接，点击显示可编辑。"
                        : "使用公网 HTTPS 文件直链。支持带有效期的链接，不跟随跳转。"
                    }
                  />
                  <div className="plugin-paste">
                    {!!summary && (
                      <GlassButton
                        size="sm"
                        variant="ghost"
                        disabled={checking}
                        data-reveal-link=""
                        onBlur={(e) => {
                          if (e.relatedTarget !== linkInput.current?.querySelector("input")) setMask(true);
                        }}
                        onMouseDown={(e) => e.preventDefault()}
                        onClick={() => {
                          setMask(!mask);
                          if (mask) linkInput.current?.querySelector("input")?.focus();
                        }}
                      >
                        {masked ? (
                          <Eye size={15} aria-hidden="true" />
                        ) : (
                          <EyeOff size={15} aria-hidden="true" />
                        )}
                        {masked ? "显示" : "隐藏"}
                      </GlassButton>
                    )}
                    {link ? (
                      <GlassButton
                        variant="ghost"
                        size="sm"
                        disabled={checking}
                        onClick={() => {
                          editLink("", true);
                          linkInput.current?.querySelector("input")?.focus();
                        }}
                      >
                        <X size={15} aria-hidden="true" />
                        清空
                      </GlassButton>
                    ) : (
                      <GlassButton
                        variant="ghost"
                        size="sm"
                        disabled={checking}
                        onClick={() => void pasteLink()}
                      >
                        <ClipboardPaste size={14} aria-hidden="true" />
                        粘贴链接
                      </GlassButton>
                    )}
                  </div>
                </div>
              ) : (
                <>
                  <label
                    className="plugin-drop"
                    data-hover={hover}
                    data-checking={checking}
                    onDragEnter={(e) => {
                      e.preventDefault();
                      setHover(true);
                    }}
                    onDragOver={(e) => {
                      e.preventDefault();
                      e.dataTransfer.dropEffect = "copy";
                      setHover(true);
                    }}
                    onDragLeave={(e) => {
                      if (!(e.relatedTarget instanceof Node) || !e.currentTarget.contains(e.relatedTarget))
                        setHover(false);
                    }}
                    onDrop={(e) => {
                      e.preventDefault();
                      setHover(false);
                      if (!checking) files(e.dataTransfer.files);
                    }}
                  >
                    <FileUp size={28} aria-hidden="true" />
                    <strong>{hover ? "松开以检查文件" : "选择文件或拖到这里"}</strong>
                    <span>支持 .abplugin.json 或 ZIP，无需解压</span>
                    <input
                      type="file"
                      aria-label="选择插件包"
                      disabled={checking}
                      accept=".json,.zip,application/json,application/zip"
                      className="sr-only"
                      onChange={(e) => {
                        if (e.target.files?.length) files(e.target.files);
                        e.target.value = "";
                      }}
                    />
                  </label>
                  <details className="plugin-disclosure">
                    <summary>或粘贴 JSON 清单</summary>
                    <GlassTextarea
                      value={pasted}
                      label="清单内容"
                      maxLength={16384}
                      autoComplete="off"
                      spellCheck={false}
                      disabled={checking}
                      rows={5}
                      className="font-mono"
                      onChange={(e) => {
                        setPasted(e.target.value);
                        setError("");
                      }}
                    />
                  </details>
                </>
              )}
              <details className="plugin-disclosure">
                <summary>校验文件 SHA-256{hash.trim() ? " · 已填写" : "（可选）"}</summary>
                <GlassInput
                  label="预期文件摘要"
                  value={hash}
                  autoComplete="off"
                  spellCheck={false}
                  disabled={checking}
                  placeholder="64 位十六进制字符"
                  hint={
                    mode === "link"
                      ? "也可在链接末尾加 #sha256=文件摘要。ZIP 请使用整包摘要。"
                      : "先填摘要再选文件，可粘贴一行 sha256sum 结果。ZIP 请使用整包摘要。"
                  }
                  onChange={(e) => {
                    setHash(e.target.value);
                    setError("");
                  }}
                />
              </details>
              <div className="glass-surface-subtle p-3 rounded-xl text-xs leading-relaxed text-[var(--ink-secondary)]">
                {mode === "link"
                  ? "检查时读取一次，本站不保存链接，也不会自动更新。"
                  : "请勿上传包含密钥的 ZIP。只读取一份 .abplugin.json，不会运行脚本。"}
                {packageLimit}
              </div>
              <div className="flex flex-wrap items-center justify-end gap-2">
                {mode === "file" && !checking && (
                  <a
                    href={catalogExample}
                    download="catalog-export.abplugin.json"
                    className="inline-flex items-center gap-1 text-xs mr-auto min-h-9 text-[var(--accent-strong)]"
                  >
                    <Download size={14} aria-hidden="true" /> 下载书目扩展示例
                  </a>
                )}
                {checking && (
                  <GlassButton variant="ghost" onClick={cancelCheck}>
                    取消读取
                  </GlassButton>
                )}
                {(mode === "link" || !!pasted.trim() || checking) && (
                  <GlassButton
                    type="submit"
                    variant="tinted"
                    disabled={mode === "link" ? !link.trim() : !pasted.trim()}
                    loading={checking}
                    pendingLabel="正在读取"
                  >
                    {mode === "link" && <Link2 size={16} aria-hidden="true" />}读取并检查
                  </GlassButton>
                )}
              </div>
            </form>
          </>
        )}
        {error && !finished && (
          <div className="text-sm space-y-2">
            <p ref={feedback} role="alert" className="text-[var(--danger)]">
              {error}
            </p>
            {!preview && mode === "link" && (
              <GlassButton size="sm" variant="subtle" onClick={() => changeSource("file")}>
                改用本地上传
              </GlassButton>
            )}
          </div>
        )}
      </div>
    </GlassModal>
  );
}
