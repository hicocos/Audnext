# Audnext Web

从仓库根目录运行以下命令，生成可交给 Nginx 的静态目录。

```bash
bash web/build.sh "$PWD/web/dist"
```

默认构建在 `/` 和 `/app/` 提供应用。公开样书目录可用 `AB_WEB_DESIGN=b` 单独构建，此时 `/` 为公开目录，登录入口位于 `/app/`。样书目录的收藏和书单保存在当前浏览器。业务 API 使用同源的 `/api/v1/`。

登录后打开有音频且拥有播放权限的书目，点击「网页播放」。可调节倍速、跳转章节或设置睡眠定时；进度会同步到读者账号。

发布时一起切换整套静态文件。入口、`/theme.css` 与 `/sw.js` 使用重新验证缓存，带版本标识的 `/assets/<版本>/` 可长期缓存。原有 Service Worker 在浏览器重新联网时迁移旧缓存。

## 中文字体与封面

网页优先使用设备字体，并提供同源 Noto Sans SC WOFF2 回退分块。重新生成分块时，将 Noto Sans SC 2.004 的可变 TTF 传给 `web/make-chinese-fonts.py`，需要 fontTools 和 Brotli。日常构建直接使用随附的分块。[字体许可](designs/shared/fonts/OFL-NotoSansSC.txt) · [封面与书目来源](designs/shared/assets/README.md)
