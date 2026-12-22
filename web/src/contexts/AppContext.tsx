import { randomUUID, withLock } from "@/lib/browser";
import { telegramReminderKey, type TelegramProof } from "@/lib/telegram";
import { CaptchaError, guardedAction, guardedRequest } from "@/lib/geetest";
import { deviceLabel, rememberDevice, savedDevice, withSavedDevice } from "@/lib/device";
import { readLibraries } from "@/lib/libraries";
import { useVisibleRefresh } from "@/hooks/useVisibleRefresh";
import { UUID_RE } from "@/lib/format";
import { siteTitle } from "@/components/Brand";
import { clearSearchHistory } from "@/lib/searchHistory";
import { rememberDownload } from "@/lib/downloadRecords";
import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useEffectEvent,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import {
  ApiError,
  AvatarUpload,
  assertIdentity,
  authorized,
  describeError,
  identityKey,
  identityScope,
  isUnauthorized,
  refreshIdentity,
  request,
  sameIdentity,
  shouldDiscardData,
} from "@/lib/api";
import { retireLegacyPlayback } from "@/lib/legacy";
import type {
  AccountRequestFn,
  FeedbackContextPayload,
  Identity,
  Library,
  MembershipInfo,
  Preferences,
  Profile,
  RegistrationMode,
  SiteInfo,
} from "@/lib/types";
import { useToast } from "./ToastContext";

const PENDING_LOGOUT_KEY = "audiobook:pending-logout";
const SITE_UPDATED = "audnext:site-updated";
const AUTH_LOCK = "audiobook-auth-transition";

export interface GraceSession {
  username: string;
  membership: MembershipInfo;
}

interface AppContextValue {
  authReady: boolean;
  sessionError: string;
  retrySession: () => void;
  showLogin: () => void;
  profileError: string;
  site: SiteInfo | null;
  sitePending: boolean;
  registrationMode: RegistrationMode;
  identity: Identity | null;
  profile: Profile | null;
  libraries: Library[];
  librariesLoaded: boolean;
  libraryError: boolean;
  activeLibrary: string;
  setActiveLibrary: (id: string) => void;
  resolvedTheme: "light" | "dark";
  toggleQuickTheme: () => void;
  saveAvatar: (image: Blob | null) => Promise<void>;
  graceSession: GraceSession | null;
  clearGraceSession: () => void;
  accountRequest: AccountRequestFn;
  login: (params: {
    username: string;
    password: string;
    telegram?: { code: string };
    newlyRegistered?: boolean;
  }) => Promise<void>;
  register: (params: {
    username: string;
    password: string;
    telegram?: TelegramProof;
    invite?: string;
    email?: string;
    email_code?: string;
  }) => Promise<boolean>;
  finishRevokedSession: () => void;
  logout: (beforeLogout?: () => Promise<unknown>) => Promise<void>;
  refreshSession: () => Promise<void>;
  refreshSite: () => Promise<RegistrationMode>;
  syncSite: (changes: Partial<SiteInfo>) => void;
  refreshProfile: () => Promise<void>;
  refreshLibraries: () => Promise<void>;
  feedbackContext: FeedbackContextPayload | null;
  openFeedback: (payload: FeedbackContextPayload) => void;
  closeFeedback: () => void;
}

const AppContext = createContext<AppContextValue | null>(null);

function resolveSystemTheme(): "light" | "dark" {
  return window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
}

// On an expired cookie the profile has not mounted yet. The saved scope is
// usable for removing this tab's histories only, never for authentication.
function clearTabRecords(subject: Identity | null, previous?: string | null) {
  if (!subject && previous) {
    const [user_id, device_id] = previous.split(":");
    if (UUID_RE.test(user_id) && UUID_RE.test(device_id)) subject = { user_id, device: { device_id } };
  }
  if (!subject) return;
  clearSearchHistory(subject);
  rememberDownload(subject);
}

async function logoutOnline(scope: string): Promise<void> {
  try {
    await request("/auth/logout", "POST");
  } catch (error) {
    if (!isUnauthorized(error)) throw error;
    const refreshed = await refreshIdentity().catch((failure) => {
      if (isUnauthorized(failure)) return undefined;
      throw failure;
    });
    if (refreshed && identityScope(refreshed) === scope) {
      await request("/auth/logout", "POST");
    }
  }
}

export function AppProvider({ children }: { children: ReactNode }) {
  const { notify } = useToast();

  const [authReady, setAuthReady] = useState(false);
  const [sessionError, setSessionError] = useState("");
  const [profileError, setProfileError] = useState("");
  const [site, setSite] = useState<SiteInfo | null>(null);
  const [sitePending, setSitePending] = useState(true);
  const siteRequest = useRef(0);
  const lastSiteCheck = useRef(0);
  const [registrationMode, setRegistrationMode] = useState<RegistrationMode>("unavailable");
  const [identity, setIdentity] = useState<Identity | null>(null);
  const [profile, setProfile] = useState<Profile | null>(null);
  const [libraries, setLibraries] = useState<Library[]>([]);
  const [librariesLoaded, setLibrariesLoaded] = useState(false);
  const [libraryError, setLibraryError] = useState(false);
  const [activeLibrary, setActiveLibraryState] = useState<string>("all");
  const [graceSession, setGraceSession] = useState<GraceSession | null>(null);
  const [feedbackContext, setFeedbackContext] = useState<FeedbackContextPayload | null>(null);

  const [themePreference, setThemePreference] = useState<Preferences["theme"]>(() => {
    const saved = localStorage.getItem("audnext:theme");
    return saved === "light" || saved === "dark" || saved === "system" ? saved : "system";
  });
  const [systemTheme, setSystemTheme] = useState<"light" | "dark">(resolveSystemTheme);
  const [fontSize, setFontSize] = useState<number>(100);

  const identityRef = useRef<Identity | null>(null);
  const loadAbortRef = useRef<AbortController | null>(null);
  const libraryRequest = useRef<AbortController | null>(null);
  const profileRequest = useRef(0);

  const resolvedTheme = themePreference === "system" ? systemTheme : themePreference;

  useEffect(() => {
    if (!identity) document.title = siteTitle(site?.name);
  }, [identity, site?.name]);

  useEffect(() => {
    const mq = window.matchMedia("(prefers-color-scheme: dark)");
    const update = () => setSystemTheme(mq.matches ? "dark" : "light");
    mq.addEventListener("change", update);
    return () => mq.removeEventListener("change", update);
  }, []);

  useEffect(() => {
    document.documentElement.dataset.theme = resolvedTheme;
    document.documentElement.style.fontSize = `${fontSize}%`;
    const color = resolvedTheme === "light" ? "#f8f8f4" : "#101918";
    document.querySelectorAll<HTMLMetaElement>('meta[name="theme-color"]').forEach((meta) => {
      meta.content = color;
    });
  }, [resolvedTheme, fontSize]);

  const applyLocalPreferences = useCallback((prefs: Preferences) => {
    setThemePreference(prefs.theme);
    setFontSize(prefs.font_size);
    try {
      localStorage.setItem("audnext:theme", prefs.theme);
    } catch {
      /* ignore */
    }
  }, []);

  const clearSignedInState = useCallback((removeStoredIdentity = false) => {
    loadAbortRef.current?.abort();
    loadAbortRef.current = null;
    libraryRequest.current?.abort();
    clearTabRecords(identityRef.current, removeStoredIdentity ? localStorage.getItem(identityKey) : null);
    if (removeStoredIdentity) localStorage.removeItem(identityKey);
    identityRef.current = null;
    setIdentity(null);
    setSessionError("");
    setProfile(null);
    setProfileError("");
    setActiveLibraryState("all");
    setFontSize(100);
    setLibraries([]);
    setLibrariesLoaded(false);
    setLibraryError(false);
    setFeedbackContext(null);
  }, []);

  const refreshSite = useCallback(async (signal?: AbortSignal): Promise<RegistrationMode> => {
    const requestId = ++siteRequest.current;
    lastSiteCheck.current = performance.now();
    setSitePending(true);
    try {
      const info = await request<SiteInfo>("/site", "GET", undefined, undefined, signal);
      const mode: RegistrationMode = info.maintenance ? "maintenance" : info.registration;
      if (requestId !== siteRequest.current || signal?.aborted) return mode;
      setSite(info);
      document.documentElement.dataset.webPlayback = info.web_playback ? "enabled" : "disabled";
      setRegistrationMode(mode);
      return mode;
    } catch {
      if (requestId === siteRequest.current && !signal?.aborted) setRegistrationMode("unavailable");
      return "unavailable";
    } finally {
      if (requestId === siteRequest.current) setSitePending(false);
    }
  }, []);

  const syncSite = useCallback(
    (changes: Partial<SiteInfo>) => {
      // Reflect the confirmed write immediately and invalidate any older site request.
      setSite((current) => current && { ...current, ...changes });
      void refreshSite();
      try {
        localStorage.setItem(SITE_UPDATED, randomUUID());
      } catch {
        // The current tab is already synchronized.
      }
    },
    [refreshSite],
  );

  const accountRequest: AccountRequestFn = useCallback(
    async <T,>(
      path: string,
      method = "GET",
      data?: object,
      key?: string,
      signal?: AbortSignal,
      ifMatch?: string,
    ): Promise<T> => {
      const subject = identityRef.current;
      if (!subject) throw new ApiError(401, "UNAUTHENTICATED", "请重新登录", 0);
      try {
        return await authorized<T>(subject, path, method, data, key, signal, undefined, ifMatch);
      } catch (error) {
        if (!signal?.aborted && isUnauthorized(error) && identityRef.current === subject) {
          const sameStored = localStorage.getItem(identityKey) === identityScope(subject);
          clearSignedInState(sameStored);
          notify("会话已失效，请重新登录", "error");
        } else if (
          !signal?.aborted &&
          error instanceof ApiError &&
          error.code === "MEDIA_CHANNEL_RESTRICTED"
        ) {
          void refreshSite();
        }
        throw error;
      }
    },
    [clearSignedInState, notify, refreshSite],
  );

  const preferenceWrite = useRef(Promise.resolve());
  const enqueuePreferences = useCallback(
    (prefs: Preferences) => {
      const subject = identityRef.current;
      const task = preferenceWrite.current.then(async () => {
        if (!subject || identityRef.current !== subject) return;
        await accountRequest("/me/preferences", "PUT", prefs);
      });
      preferenceWrite.current = task.catch(() => undefined);
      return task;
    },
    [accountRequest],
  );

  const avatarVersion = useRef(0);
  const saveAvatar = useCallback(
    async (image: Blob | null) => {
      const subject = identityRef.current;
      let upload: AvatarUpload | undefined;
      if (image) {
        // Only a proof goes to the authorization endpoint. The JPEG stays in
        // this tab until the server confirms the policy for the current session.
        const permit = await guardedAction(profile?.administrator ? null : site, "avatar", (geetest) =>
          accountRequest<{ upload_token: string | null }>("/me/avatar/authorize", "POST", { geetest }),
        );
        if (!subject || identityRef.current !== subject) throw new Error("账号已变化，请重新选择头像");
        if (permit?.upload_token !== null && !/^[a-zA-Z0-9_-]{43}$/.test(permit?.upload_token ?? ""))
          throw new Error("无法确认头像上传权限，请重试");
        upload = new AvatarUpload(image, permit.upload_token);
      }
      const result = await accountRequest<{ avatar_id: string } | undefined>(
        "/me/avatar",
        image ? "PUT" : "DELETE",
        upload,
      );
      if (!subject || identityRef.current !== subject) return;
      avatarVersion.current++;
      setProfile((current) => current && { ...current, avatar_id: result?.avatar_id ?? null });
    },
    [accountRequest, site, profile?.administrator],
  );

  const toggleQuickTheme = useCallback(() => {
    const theme = resolvedTheme === "dark" ? "light" : "dark";
    const prefs: Preferences = { theme, font_size: fontSize };
    applyLocalPreferences(prefs);
    const subject = identityRef.current;
    if (!subject) return;
    setProfile((current) => current && { ...current, preferences: prefs });
    void enqueuePreferences(prefs).catch(() => {
      if (identityRef.current === subject) notify("主题已在本机切换，暂时无法同步到账号", "info");
    });
  }, [resolvedTheme, applyLocalPreferences, fontSize, enqueuePreferences, notify]);

  const refreshProfile = useCallback(async () => {
    const subject = identityRef.current;
    if (!subject) return;
    const signal = loadAbortRef.current?.signal;
    const requestId = ++profileRequest.current;
    const isCurrent = () =>
      !signal?.aborted && subject === identityRef.current && requestId === profileRequest.current;
    setProfileError("");
    try {
      const version = avatarVersion.current;
      const preferences = preferenceWrite.current;
      await preferences;
      if (!isCurrent()) return;
      const current = await accountRequest<Profile>("/me", "GET", undefined, undefined, signal);
      if (!isCurrent()) return;
      const themeChanged = preferences !== preferenceWrite.current;
      setProfile((previous) => ({
        ...current,
        avatar_id: previous && version !== avatarVersion.current ? previous.avatar_id : current.avatar_id,
        preferences: previous && themeChanged ? previous.preferences : current.preferences,
      }));
      if (!themeChanged) applyLocalPreferences(current.preferences);
    } catch (error) {
      if (!isCurrent()) return;
      setProfileError(describeError(error));
      throw error;
    }
  }, [accountRequest, applyLocalPreferences]);

  const refreshLibraries = useCallback(async () => {
    const subject = identityRef.current;
    if (!subject) return;
    libraryRequest.current?.abort();
    const controller = new AbortController();
    libraryRequest.current = controller;
    const { signal } = controller;
    try {
      const list = await readLibraries(accountRequest, "/libraries", signal);
      if (signal.aborted || subject !== identityRef.current) return;
      setLibraries(list);
      setLibrariesLoaded(true);
      setLibraryError(false);

      const saved = localStorage.getItem(`audiobook:library:${subject.user_id}`) ?? "";
      const valid = saved === "all" || list.some((l) => l.library_id === saved);
      setActiveLibraryState(valid ? saved : "all");
    } catch (error) {
      if (signal.aborted || subject !== identityRef.current) return;
      if (shouldDiscardData(error)) setLibraries([]);
      setLibraryError(true);
      setLibrariesLoaded(true);
    }
  }, [accountRequest]);

  const setActiveLibrary = useCallback(
    (id: string) => {
      setActiveLibraryState(id);
      const subject = identityRef.current;
      if (!subject) return;
      try {
        localStorage.setItem(`audiobook:library:${subject.user_id}`, id);
      } catch {
        notify("书库已切换，浏览器未能保存本次选择", "info");
      }
    },
    [notify],
  );

  useVisibleRefresh(
    identity ? identityScope(identity) : false,
    () => {
      void accountRequest("/me/presence", "PUT").catch(() => undefined);
    },
    60_000,
    { immediate: true, minInterval: 55_000 },
  );

  const enterSignedIn = useCallback(
    async (next: Identity, initial = false) => {
      const current = identityRef.current;
      if (current && !sameIdentity(current, next)) {
        clearSignedInState(false);
      }
      localStorage.setItem(identityKey, identityScope(next));
      localStorage.removeItem(PENDING_LOGOUT_KEY);
      setSessionError("");
      // Keep the player and its pending progress branch across an access-cookie refresh.
      if (!current || !sameIdentity(current, next)) {
        identityRef.current = next;
        setIdentity(next);
      }
      setGraceSession(null);

      loadAbortRef.current?.abort();
      const controller = new AbortController();
      loadAbortRef.current = controller;

      await Promise.allSettled([
        refreshProfile(),
        refreshLibraries(),
        !initial && refreshSite(controller.signal),
      ]);
    },
    [clearSignedInState, refreshLibraries, refreshProfile, refreshSite],
  );

  const bootSession = useCallback(async () => {
    const pending = localStorage.getItem(PENDING_LOGOUT_KEY);
    if (pending) {
      await withLock<void>(AUTH_LOCK, async () => {
        if (localStorage.getItem(PENDING_LOGOUT_KEY) !== pending) return;
        clearSignedInState(false);
        try {
          const current = await refreshIdentity();
          if (identityScope(current) === pending) await logoutOnline(pending);
          localStorage.removeItem(PENDING_LOGOUT_KEY);
        } catch (error) {
          if (isUnauthorized(error)) localStorage.removeItem(PENDING_LOGOUT_KEY);
        }
      });
      setAuthReady(true);
      return;
    }

    const previous = localStorage.getItem(identityKey);
    try {
      const next = await refreshIdentity();
      if (localStorage.getItem(identityKey) !== previous || localStorage.getItem(PENDING_LOGOUT_KEY)) return;
      await enterSignedIn(next, true);
    } catch (error) {
      if (localStorage.getItem(identityKey) !== previous) return;
      if (isUnauthorized(error)) {
        clearSignedInState(true);
      } else if (previous && !identityRef.current) {
        setSessionError(describeError(error));
      }
    } finally {
      setAuthReady(true);
    }
  }, [clearSignedInState, enterSignedIn]);

  const retrySession = useCallback(() => {
    setAuthReady(false);
    void bootSession();
  }, [bootSession]);
  const reconnect = useEffectEvent(() => {
    void refreshSite();
    // Leave a sign-in or registration form alone when connectivity returns.
    if (sessionError && authReady) retrySession();
    else if (localStorage.getItem(PENDING_LOGOUT_KEY)) void bootSession();
  });

  const started = useRef(false);
  useEffect(() => {
    if (!started.current) {
      started.current = true;
      void retireLegacyPlayback();
      void refreshSite();
      void bootSession();
    }

    const onVisibility = () => {
      if (
        document.visibilityState === "visible" &&
        navigator.onLine &&
        performance.now() - lastSiteCheck.current >= 90_000
      ) {
        void refreshSite();
      }
    };
    const onOnline = () => reconnect();
    const onStorage = (event: StorageEvent) => {
      if (event.key === SITE_UPDATED && navigator.onLine) void refreshSite();
      if (
        (event.key === identityKey || event.key === null) &&
        identityRef.current &&
        event.newValue !== identityScope(identityRef.current)
      ) {
        clearSignedInState(false);
        notify("浏览器中的登录身份已变化", "info");
      }
    };
    const onInvalid = (event: Event) => {
      const detail = (event as CustomEvent<string>).detail;
      if (
        identityRef.current &&
        detail === identityScope(identityRef.current) &&
        localStorage.getItem(identityKey) === detail
      ) {
        clearSignedInState(true);
        notify("会话已失效，请重新登录", "error");
      }
    };

    document.addEventListener("visibilitychange", onVisibility);
    window.addEventListener("online", onOnline);
    window.addEventListener("storage", onStorage);
    window.addEventListener("audiobook-identity-invalid", onInvalid);

    return () => {
      document.removeEventListener("visibilitychange", onVisibility);
      window.removeEventListener("online", onOnline);
      window.removeEventListener("storage", onStorage);
      window.removeEventListener("audiobook-identity-invalid", onInvalid);
    };
  }, [bootSession, clearSignedInState, notify, refreshSite]);

  const finishLogin = useCallback(
    async (username: string, next: Identity) => {
      // A fresh sign-in gets its own reminder. Cookie refreshes and reloads
      // keep the reader's choice for this tab.
      try {
        sessionStorage.removeItem(telegramReminderKey);
      } catch {
        // In-memory dismissal still works when session storage is unavailable.
      }
      await enterSignedIn(next);
      if (identityRef.current && sameIdentity(identityRef.current, next))
        rememberDevice(username, next.device.device_id);
    },
    [enterSignedIn],
  );

  const login: AppContextValue["login"] = useCallback(
    async ({ username, password, telegram, newlyRegistered }) => {
      return withLock(AUTH_LOCK, async () => {
        const storedDevice = newlyRegistered ? null : savedDevice(username);
        const credentials = { username, password };
        try {
          const device_name = deviceLabel();
          const next = await withSavedDevice(storedDevice, (device_id) =>
            guardedRequest<Identity>(site, "login", "/auth/login", {
              ...credentials,
              telegram,
              device_name,
              transport: "web",
              device_id,
            }),
          );
          await finishLogin(username, next);
          if (telegram && identityRef.current && sameIdentity(identityRef.current, next))
            notify("已绑定 Telegram 并登录", "success");
        } catch (error) {
          if (isUnauthorized(error)) {
            throw new Error("登录失败，请检查账号和密码，或使用恢复码重设密码。");
          }
          if (error instanceof ApiError && error.code === "MEMBERSHIP_EXPIRED") {
            try {
              const membership = await guardedRequest<MembershipInfo>(
                site,
                "login",
                "/auth/membership-points",
                credentials,
              );
              if (membership.membership_status === "active") {
                notify("服务期限已更新，请重新登录。", "info");
                return;
              }
              setGraceSession({ username, membership });
              return;
            } catch {
              throw new Error("账号已到期，暂时无法打开续期页。请重新登录或联系书库管理员。");
            }
          }
          if (error instanceof ApiError && error.code.startsWith("TELEGRAM_")) {
            void refreshSite();
            throw error;
          }
          if (error instanceof CaptchaError) throw error;
          if (error instanceof ApiError && error.code.startsWith("GEETEST_")) void refreshSite();
          throw new Error(describeError(error));
        }
      });
    },
    [finishLogin, notify, site, refreshSite],
  );

  const register: AppContextValue["register"] = useCallback(
    (input) =>
      guardedAction(site, "join", async (geetest) => {
        if (!geetest) {
          // Registration did not verify the reader. Apply the normal login policy.
          await request("/auth/join", "POST", input);
          try {
            await login({ username: input.username, password: input.password, newlyRegistered: true });
            return true;
          } catch {
            return false;
          }
        }
        return withLock(AUTH_LOCK, async () => {
          const created = await request<Identity | { user_id: string }>("/auth/join", "POST", {
            ...input,
            web_device_name: deviceLabel(),
            geetest,
          });
          // A 201 always commits registration. Don't repeat it or prompt for a
          // second challenge if the server could not establish the web session.
          if (!("device" in created)) return false;
          try {
            await finishLogin(input.username, created);
            return true;
          } catch {
            return false;
          }
        });
      }),
    [site, login, finishLogin],
  );

  // Password changes and revoking this device both invalidate the session
  // server-side. Do not retry logout against a subsequently refreshed account.
  const finishRevokedSession = useCallback(() => {
    if (!identity || identityRef.current !== identity) return;
    const sameStored = localStorage.getItem(identityKey) === identityScope(identity);
    clearSignedInState(sameStored);
    history.replaceState(null, "", window.location.pathname);
  }, [identity, clearSignedInState]);

  const logout = useCallback(
    async (beforeLogout?: () => Promise<unknown>) => {
      await withLock(AUTH_LOCK, async () => {
        const current = identityRef.current;
        if (!current || localStorage.getItem(identityKey) !== identityScope(current)) return;
        const scope = identityScope(current);
        const confirmed = await beforeLogout?.();
        if (identityRef.current !== current || localStorage.getItem(identityKey) !== scope) return;
        let pending = true;
        try {
          localStorage.setItem(PENDING_LOGOUT_KEY, scope);
        } catch {
          // A full browser store cannot remember an offline logout. Confirm
          // the cookie has been revoked before reporting that the user left.
          pending = false;
          try {
            await logoutOnline(scope);
          } catch {
            notify("无法保存退出请求，请联网后再次退出登录", "error");
            return;
          }
          if (identityRef.current !== current || localStorage.getItem(identityKey) !== scope) return;
        }
        clearSignedInState(true);
        history.replaceState(null, "", window.location.pathname);
        try {
          if (pending) {
            await logoutOnline(scope);
            localStorage.removeItem(PENDING_LOGOUT_KEY);
          }
          if (confirmed === false)
            notify("已退出登录。未确认的播放记录仍保留在本机，请用原账号登录后同步。", "info");
          else notify("已退出登录", "success");
        } catch {
          notify("已退出本机，连接恢复后将确认服务器退出", "info");
        }
      });
    },
    [clearSignedInState, notify],
  );

  const refreshSession = useCallback(async () => {
    const subject = identityRef.current;
    if (!subject) return;
    assertIdentity(subject);
    try {
      const next = await refreshIdentity();
      if (identityRef.current !== subject) return;
      assertIdentity(subject);
      if (!sameIdentity(subject, next)) throw new ApiError(401, "UNAUTHENTICATED", "登录身份已变化", 0);
      await enterSignedIn(next);
      if (identityRef.current === subject) notify("会话已刷新", "success");
    } catch (error) {
      if (isUnauthorized(error) && identityRef.current === subject)
        clearSignedInState(localStorage.getItem(identityKey) === identityScope(subject));
      throw error;
    }
  }, [enterSignedIn, clearSignedInState, notify]);

  const value = useMemo<AppContextValue>(
    () => ({
      authReady,
      sessionError,
      retrySession,
      showLogin: () => setSessionError(""),
      profileError,
      site,
      sitePending,
      registrationMode,
      identity,
      profile,
      libraries,
      librariesLoaded,
      libraryError,
      activeLibrary,
      setActiveLibrary,
      resolvedTheme,
      toggleQuickTheme,
      saveAvatar,
      graceSession,
      clearGraceSession: () => setGraceSession(null),
      accountRequest,
      login,
      register,
      finishRevokedSession,
      logout,
      refreshSession,
      refreshSite,
      syncSite,
      refreshProfile,
      refreshLibraries,
      feedbackContext,
      openFeedback: setFeedbackContext,
      closeFeedback: () => setFeedbackContext(null),
    }),
    [
      authReady,
      sessionError,
      retrySession,
      profileError,
      site,
      sitePending,
      registrationMode,
      identity,
      profile,
      libraries,
      librariesLoaded,
      libraryError,
      activeLibrary,
      setActiveLibrary,
      resolvedTheme,
      toggleQuickTheme,
      saveAvatar,
      graceSession,
      accountRequest,
      login,
      register,
      finishRevokedSession,
      logout,
      refreshSession,
      refreshSite,
      syncSite,
      refreshProfile,
      refreshLibraries,
      feedbackContext,
    ],
  );

  return <AppContext.Provider value={value}>{children}</AppContext.Provider>;
}

export function useApp(): AppContextValue {
  const ctx = useContext(AppContext);
  if (!ctx) throw new Error("useApp must be used within AppContext");
  return ctx;
}
