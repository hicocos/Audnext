# Docker 命名卷的停机备份与恢复

以下示例适用于源码仓库根目录的 Compose 部署。在 Bash 中执行。备份包含数据库、`api-secrets` 卷中的邀请码密钥、发信密钥、封面、转码文件和已有的旧版音轨对象，请放在只有管理员可读且有足够空间的位置。默认扫描直接读取宿主机原音频，命名卷备份不包含这些原音频。请单独备份完整书库及其中的 `.audiobook-root`，恢复后核对挂载身份并重新扫描。恢复时务必一并还原原始密钥卷，以便继续复制未使用的邀请码并解密已保存的 Telegram 机器人令牌。若单独指定 `AB_TELEGRAM_KEY_FILE`，请另存并恢复该密钥。同时保存 Git 提交号、`.env`、自有 TLS 文件及启用 App 时的证书配置。

## 保存一致的备份

在实例正常运行时执行。停止服务后，所有数据卷将保持在同一个停写点。

```bash
(
  set -eu
  umask 077
  backup_dir="$HOME/audnext-backup-$(date +%Y%m%d-%H%M%S)"
  mkdir -m 700 "$backup_dir"
  api=$(docker compose ps -q api)
  project=$(docker inspect -f '{{ index .Config.Labels "com.docker.compose.project" }}' "$api")
  image=$(docker inspect -f '{{.Image}}' "$api")
  git rev-parse HEAD > "$backup_dir/REVISION"
  docker compose stop
  for volume in pg-data media postgres-secrets owner-secrets api-secrets worker-secrets smtp-secrets tls edge-logs; do
    docker volume inspect "${project}_${volume}" >/dev/null
    docker run --rm --network none --mount "type=volume,src=${project}_${volume},dst=/data,readonly" \
      --entrypoint tar "$image" --numeric-owner -cpf - -C /data . > "$backup_dir/$volume.tar"
  done
  (cd "$backup_dir" && sha256sum REVISION *.tar > SHA256SUMS)
  docker compose up -d
  printf '备份目录 %s\n' "$backup_dir"
)
```

任一卷复制失败时，保留原实例的数据卷，排除错误后再备份。需要先恢复服务可运行 `docker compose up -d`。

## 恢复到空卷

以下步骤适用于同一主机、同一原始书库目录。准备对应 `REVISION` 的源码和原来的挂载配置。使用新的 Compose 项目名和空卷，选择空闲端口，或保持原实例停止。若更换磁盘或移动原始书库，请同时核对扫描根登记的设备、inode 和标记。[扫描根与恢复说明](../README.md)

```bash
(
  set -eu
  read -r -p '备份目录的完整路径：' backup_dir
  (cd "$backup_dir" && sha256sum --check SHA256SUMS)
  bash deploy/docker/pull-image.sh
  docker compose create
  api=$(docker compose ps -aq api)
  project=$(docker inspect -f '{{ index .Config.Labels "com.docker.compose.project" }}' "$api")
  image=$(docker inspect -f '{{.Image}}' "$api")
  for volume in pg-data media postgres-secrets owner-secrets api-secrets worker-secrets smtp-secrets tls edge-logs; do
    docker run --rm -i --network none --mount "type=volume,src=${project}_${volume},dst=/data" \
      --entrypoint sh "$image" -ec \
      'test -z "$(ls -A /data)" && tar --numeric-owner -xpf - -C /data' < "$backup_dir/$volume.tar"
  done
  docker compose up -d
)
```

使用原管理员账号和密码登录，打开一本已发布的书并播放音频。新实例验证完成后再处理旧实例。
