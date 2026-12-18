#!/usr/bin/env bash
# Audnext installer and manager. Adapted from hicocos/boxlist install.sh (MIT).
# Menu layout adapted from OpenList-Resource/script/v4.sh (MIT),
# by ILoveScratch and the OpenList Dev Team.
# Copyright (c) 2025 The OpenList Projects Contributors
# Permission is hereby granted, free of charge, to any person obtaining a copy
# of this software and associated documentation files (the "Software"), to deal
# in the Software without restriction, including without limitation the rights
# to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
# copies of the Software, and to permit persons to whom the Software is
# furnished to do so, subject to the following conditions:
# The above copyright notice and this permission notice shall be included in
# all copies or substantial portions of the Software.
# THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
# IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
# FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
# AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
# LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
# OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
# THE SOFTWARE.

set -Eeuo pipefail
umask 077

die() { printf '错误：%s\n' "$*" >&2; exit 1; }
note() { printf '%s\n' "$*"; }
heading() { printf '\n%s%s%s\n\n' "$green" "$1" "$reset"; }
usage() {
    cat <<'HELP'
Audnext 安装与管理
  sudo bash install-audnext.sh install --install-docker
  sudo audnext [命令] [选项]

不带命令打开管理菜单。交互安装时选 1，端口和书库目录均可回车使用默认值。
  install                   安装到独立目录
  start / stop / restart    启动、停止、重启
  status / logs             查看地址、目录、服务状态或最近的日志
  library [--library 目录]  查看书库挂载，交互更换或指定新目录
  configure                 修改端口、监听地址和反向代理站点地址
  password [--user 账号]    生成一次性密码恢复码
  update                    备份后更新，保留数据和设置
  backup [--backup-dir 目录] 停机备份数据库、媒体卷、密钥和配置，不含原始音频
  restore [--from 备份目录] 核对备份并恢复，原始书库需单独保存
  script-update             仅更新管理脚本
  uninstall                 默认保留数据，start 可重新启动
  docker / system / about   Docker 菜单、系统状态和关于
  schedule                  管理定时更新

选项
  --dir PATH                安装目录，默认 /opt/audnext
  --name NAME               新安装的 Compose 项目名，默认 audnext
  --port PORT               HTTP 端口，默认 8080
  --bind IP                 监听 IPv4 地址，默认 0.0.0.0
  --site-url URL            反代的 HTTPS 地址，留空时按请求地址访问
  --library PATH            书库绝对路径，默认 安装目录/library
  --install-docker          缺少 Docker 时允许通过 Docker 官方脚本安装
  --image IMAGE             指定本机或远端镜像，覆盖自动选版
  --archive FILE            导入本地应用镜像，旁边需有同名 .sha256 文件
  --version vX.Y.Z          使用指定正式版
  --non-interactive         跳过菜单，按传入参数及默认值运行
  --yes                     非交互确认停止服务或恢复备份
  --purge --confirm NAME    彻底卸载时需输入项目名，始终保留书库和备份
  --help                    显示帮助
HELP
}

script=$(realpath -- "${BASH_SOURCE[0]}")
command_name=menu
if (( $# )) && [[ $1 != -* ]]; then command_name=$1; shift; fi
original_options=("$@")
dir=/opt/audnext
if [[ ${script##*/} == audnext.sh && -f ${script%/*}/.audnext-managed ]]; then dir=${script%/*}; fi
project=audnext
port=8080
bind=0.0.0.0
site=
library=
image=
archive=
version=
account=
backup_dir=
restore_from=
confirm=
install_docker=false
interactive=false
yes=false
purge=false
named=false
port_given=false
bind_given=false
library_given=false
site_given=false
green='' reset=''
if [[ -t 0 && -t 1 ]]; then
    interactive=true
    if [[ ${TERM:-dumb} != dumb && -z ${NO_COLOR:-} ]]; then green=$'\033[1;32m'; reset=$'\033[0m'; fi
fi
while (( $# )); do
    case "$1" in
        -h|--help) usage; exit 0 ;;
        --non-interactive) interactive=false ;;
        --install-docker) install_docker=true ;;
        --yes) yes=true ;;
        --purge) purge=true ;;
        --dir|--name|--port|--bind|--site-url|--library|--library-dir|--image|--archive|--version|--user|--backup-dir|--from|--confirm)
            (( $# >= 2 )) || die "$1 缺少参数"
            case "$1" in
                --dir) dir=$2 ;;
                --name) project=$2; named=true ;;
                --port) port=$2; port_given=true ;;
                --bind) bind=$2; bind_given=true ;;
                --site-url) site=$2; site_given=true ;;
                --library|--library-dir) library=$2; library_given=true ;;
                --image) image=$2 ;;
                --archive) archive=$2 ;;
                --version) version=$2 ;;
                --user) account=$2 ;;
                --backup-dir) backup_dir=$2 ;;
                --from) restore_from=$2 ;;
                --confirm) confirm=$2 ;;
            esac
            shift ;;
        *) die "未知选项 $1，请查看 --help" ;;
    esac
    shift
done
case "$command_name" in
    menu|install|update|start|stop|restart|status|logs|password|library|configure|backup|restore|uninstall|system|about|docker|schedule|script-update|shell|remove-container) ;;
    *) die "未知命令 $command_name，请查看 --help" ;;
esac
[[ $(uname -s) == Linux ]] || die '仅支持 Linux'
[[ $dir == /* && $dir != *[[:cntrl:]]* ]] || die '安装目录必须使用绝对路径'
dir=$(realpath -m -- "$dir")
[[ $dir != / && $dir != *[[:cntrl:]]* ]] || die '请使用独立的安装目录'
marker=$dir/.audnext-managed
manager=$dir/audnext.sh
registry=ghcr.io/hicocos/audnext
repo=https://github.com/hicocos/Audnext
raw=https://raw.githubusercontent.com/hicocos/Audnext/main/install.sh
timeout_seconds=${AUDNEXT_READY_TIMEOUT:-300}
[[ $timeout_seconds =~ ^[1-9][0-9]{0,4}$ ]] || die 'AUDNEXT_READY_TIMEOUT 必须是正整数秒数'
volumes=(pg-data media postgres-secrets owner-secrets api-secrets worker-secrets smtp-secrets tls edge-logs)

valid_port() { [[ $1 =~ ^[1-9][0-9]{0,4}$ ]] && (( $1 <= 65535 )); }
valid_bind() {
    local part
    local -a octets
    [[ $1 =~ ^[0-9]+(\.[0-9]+){3}$ ]] || return 1
    IFS=. read -r -a octets <<<"$1"
    for part in "${octets[@]}"; do
        [[ $part =~ ^(0|[1-9][0-9]{0,2})$ ]] && (( part < 256 )) || return 1
    done
}
valid_site() {
    local host
    [[ -n $1 ]] || return 0
    [[ $1 =~ ^https://([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?)(\.[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?)*(:[0-9]+)?$ ]] || return 1
    host=${1#https://}
    if [[ $host == *:* ]]; then
        valid_port "${host##*:}" && [[ ${host##*:} != 443 ]] || return 1
        host=${host%:*}
    fi
    (( ${#host} <= 253 )) || return 1
    [[ ! $host =~ ^[.0-9]+$ ]] || valid_bind "$host"
}
valid_project() { [[ $1 =~ ^[a-z0-9][a-z0-9_-]{0,55}$ ]]; }
valid_image() { [[ $1 =~ ^[a-zA-Z0-9][a-zA-Z0-9._/:@-]*$ ]]; }
ask() {
    local answer
    if [[ $interactive == true ]]; then
        read -r -p "$1 [y/N] " answer || return 1
        [[ $answer == [yY] ]]
    else
        [[ $yes == true ]]
    fi
}
about() {
    heading 'Audnext · 有声书服务器'
    printf '  项目  %s\n  文档  https://docs.audnext.com/\n' "$repo"
    note '  Linux AMD64 / ARM64 · Docker Compose'
    note '  管理菜单基于 BoxList 与 OpenList 管理脚本（MIT）'
}

panel() {
    local choice action
    local -a args
    [[ $interactive == true ]] || die '管理菜单需要交互终端，请指定命令或使用 --help'
    while true; do
        if [[ -n $green ]]; then printf '\033[H\033[2J'; fi
        heading '欢迎使用 Audnext 管理脚本'
        cat <<'MENU'
基础功能：
1、安装 Audnext
2、更新 Audnext
3、卸载 Audnext
-------------------
服务管理：
4、查看状态
5、密码管理
6、启动 Audnext
7、停止 Audnext
8、重启 Audnext
9、书库目录（查看 / 更改）
-------------------
配置管理：
10、备份数据和配置
11、恢复数据和配置
-------------------
高级选项：
12、Docker 管理
13、定时更新
14、系统状态
15、关于
-------------------
0、退出脚本
MENU
        read -r -p '请输入选项 [0-15]：' choice || return 0
        case "$choice" in
            1) action=install ;; 2) action=update ;; 3) action=uninstall ;;
            4) action=status ;; 5) action=password ;; 6) action=start ;;
            7) action=stop ;; 8) action=restart ;; 9) action=library ;;
            10) action=backup ;; 11) action=restore ;; 12) action=docker ;;
            13) action=schedule ;; 14) action=system ;; 15) action=about ;;
            0) return 0 ;;
            *) note '无效的选项'; continue ;;
        esac
        args=(--dir "$dir")
        if [[ $action == install || $action == docker ]]; then args=("${original_options[@]}"); fi
        AUDNEXT_MENU_CHILD=1 bash "$script" "$action" "${args[@]}" || true
        if [[ $action == uninstall && ! -f $marker ]]; then return 0; fi
        read -r -s -n1 -p '按任意键继续 ... ' _ || return 0
        printf '\n'
    done
}
docker_panel() {
    local choice action
    [[ $interactive == true ]] || die 'Docker 管理需要交互终端'
    heading 'Docker 管理'
    printf '%s\n' '1、安装 Audnext' '2、进入容器' '3、查看服务日志' '4、查看容器状态' \
        '5、停止服务' '6、启动服务' '7、重启服务' '8、删除容器（保留数据）' \
        '9、修改访问端口和站点地址' '10、更新管理脚本' '0、返回主菜单'
    read -r -p '请输入选项 [0-10]：' choice || return 0
    case "$choice" in
        1) AUDNEXT_MENU_CHILD=1 bash "$script" install "${original_options[@]}"; return ;;
        2) action=shell ;; 3) action=logs ;; 4) action=status ;;
        5) action=stop ;; 6) action=start ;; 7) action=restart ;;
        8) action='remove-container' ;; 9) action=configure ;; 10) action='script-update' ;;
        0) return 0 ;; *) die '无效的选项' ;;
    esac
    bash "$script" "$action" --dir "$dir"
}
if [[ $command_name == install && $interactive == true && ${AUDNEXT_MENU_CHILD:-0} != 1 ]]; then
    command_name=menu
fi
case "$command_name" in
    menu) panel; exit ;;
    docker) docker_panel; exit ;;
    about) about; exit ;;
    system)
        heading '系统状态'
        uname -srmo
        df -h / "$dir" 2>/dev/null || df -h /
        if command -v free >/dev/null; then free -h; fi
        if [[ -f $marker ]]; then bash "$script" status --dir "$dir"; else note 'Audnext 未安装'; fi
        exit ;;
esac
if [[ $command_name != install ]]; then
    [[ -f $marker && ! -L $marker ]] || die "未找到脚本管理的实例：$dir。请先在菜单选择 1 安装。"
    [[ $named == false ]] || die '已有实例的项目名由安装记录确定'
    IFS= read -r project <"$marker"
fi
valid_project "$project" || die '项目名只能包含小写英文字母、数字、短横线和下划线，并以字母或数字开头'
[[ -z $image || -z $version ]] || die '--image 和 --version 只能选一个'
[[ -z $archive || ( -z $image && -z $version ) ]] || die '--archive 与 --image 或 --version 不能同时使用'
[[ -z $image ]] || valid_image "$image" || die '镜像名无效'
[[ -z $version || $version =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || die '版本号应为 v主版本.次版本.修订号'
if [[ $command_name == install && ( -e $marker || -L $marker ) ]]; then
    die "此目录已安装，请使用 start 或 update：$dir"
fi

# No eval/source of the installation's .env. Only read our own single-quoted
# entries. The full file (including operator additions) is passed to Compose.
for utility in curl flock timeout realpath sha256sum tar; do
    command -v "$utility" >/dev/null || die "缺少 $utility，请先安装"
done
work=$(mktemp -d)
resume_previous=false
cleanup() {
    if [[ $resume_previous == true ]]; then
        note '操作中断，正在重新启动原服务…' >&2
        compose up -d --no-build >&2 || note '请用 start 重试。' >&2
    fi
    rm -rf -- "$work"
}
trap cleanup EXIT
check_docker() {
    local endpoint
    if ! command -v docker >/dev/null; then
        [[ $command_name == install ]] || die '找不到 Docker'
        if [[ $install_docker != true ]]; then
            if [[ $interactive != true ]] || ! ask '未安装 Docker，是否使用 Docker 官方脚本安装？'; then
                die '请先安装 Docker，或传入 --install-docker'
            fi
        fi
        (( EUID == 0 )) || die '安装 Docker 需要 root 权限，请使用 sudo bash 运行'
        curl -fsSL --retry 2 --connect-timeout 10 https://get.docker.com -o "$work/docker.sh"
        sh "$work/docker.sh"
    fi
    platform=$(timeout 15 docker version --format '{{.Server.Os}}/{{.Server.Arch}}') || die 'Docker 服务不可用，请检查服务和权限'
    case "$platform" in
        linux/amd64|linux/arm64) arch=${platform#linux/} ;;
        *) die "暂不支持 Docker 平台 $platform，请使用 Linux AMD64 / ARM64" ;;
    esac
    endpoint=${DOCKER_HOST:-}
    if [[ -z $endpoint || -n ${DOCKER_CONTEXT:-} ]]; then
        endpoint=$(docker context inspect --format '{{.Endpoints.docker.Host}}')
    fi
    [[ $endpoint == unix://* ]] || die '书库使用本机路径，请在 Docker 所在主机上运行安装脚本'
    timeout 10 docker compose version >/dev/null 2>&1 || die '请先安装 Docker Compose 插件'
    if [[ $command_name == install ]]; then
        docker compose up --help | grep -q -- '--wait-timeout' || die '需要支持 up --wait-timeout 的新版 Docker Compose 插件'
    fi
}

compose() {
    local -a files=(-f "$dir/compose.yaml")
    if [[ -f $dir/compose.override.yaml ]]; then files+=(-f "$dir/compose.override.yaml"); fi
    if [[ -f $dir/compose.data.yaml ]]; then files+=(-f "$dir/compose.data.yaml"); fi
    env -u AB_WEB_BIND -u AB_WEB_PORT -u AB_HTTP_ONLY -u AB_PUBLIC_ORIGIN -u AB_TLS_DIR \
        -u AB_LIBRARY_DIR -u AB_LIBRARY_TARGET -u AUDNEXT_IMAGE -u AB_WEB_SETUP \
        -u COMPOSE_FILE -u COMPOSE_PROFILES -u COMPOSE_ENV_FILES \
        COMPOSE_PROGRESS=quiet docker compose --project-directory "$dir" -p "$project" --env-file "$dir/.env" "${files[@]}" "$@"
}
lock_dir() {
    exec 9<"$dir"
    flock -n 9 || die '另一个管理操作正在进行，请稍后重试'
}

prompt_port() {
    local input
    while true; do
        read -r -p "HTTP 访问端口 [$port]：" input || exit 1
        if valid_port "${input:-$port}"; then port=${input:-$port}; return 0; fi
        note '请输入 1 至 65535 之间的端口号。'
    done
}
library_path() {
    local path=$1
    [[ $path == /* && $path != *[[:cntrl:]]* && $path != *"'"* && $path != *\\* && $path != *:* ]] || {
        note '请填写绝对路径，不能包含控制字符、单引号、反斜线或冒号。' >&2; return 1;
    }
    path=$(realpath -m -- "$path") || return 1
    [[ $path != *[[:cntrl:]]* && $path != *"'"* && $path != *\\* && $path != *:* ]] || return 1
    case "$path/" in
        //|/bin/*|/boot/*|/dev/*|/etc/*|/lib/*|/lib64/*|/proc/*|/run/*|/sbin/*|/sys/*|/usr/*|/var/lib/docker/*|/var/lib/containerd/*|/opt/audiobook/*|/srv/audiobook/media/*)
            note '请选择独立的有声书目录，避免挂载系统文件或覆盖应用文件。' >&2; return 1 ;;
    esac
    if [[ "$dir/" == "$path/"* || "$path/" == "$dir/deploy/"* || "$path/" == "$dir/backups/"* ||
          $path == "$dir/."* || $path == "$dir/compose."* || $path == "$manager" ||
          "$path" == /opt || "$path" == /srv || "$path" == /srv/audiobook || "$path" == /var ||
          "$path" == /home || "$path" == /root || "$path" == /tmp ]]; then
        note '书库不能包含安装目录、配置、备份或应用数据。' >&2; return 1
    fi
    if [[ -e $path && ! -d $path ]]; then note "路径不是目录：$path" >&2; return 1; fi
    printf '%s\n' "$path"
}
choose_library() {
    local input
    if [[ $interactive == true && $library_given == false ]]; then
        note '可直接填写已有的有声书目录。宿主机和容器使用相同的路径，容器只读。'
        while true; do
            IFS= read -r -p "书库目录（回车使用 $dir/library）：" input || exit 1
            if library=$(library_path "${input:-$dir/library}"); then return 0; fi
        done
    else
        library=$(library_path "${library:-$dir/library}") || die '书库路径不可用'
    fi
}
prepare_library() {
    local path=$1 ref=$2 stamp=$1/.audiobook-root uid
    if [[ ! -d $path ]]; then
        (umask 022; mkdir -p -- "$path") || die "无法创建目录：$path"
    fi
    [[ $(realpath -e -- "$path") == "$path" ]] || die '书库路径发生变化，请重新指定'
    local create=false
    if [[ ! -e $stamp && ! -L $stamp ]]; then
        create=true
    elif [[ ! -f $stamp || -L $stamp || $(stat -c '%s' -- "$stamp") -gt 40 ]]; then
        die "书库标记不是有效的普通文件：$stamp，已保留原文件"
    fi
    for uid in 18001 18002; do
        docker run --rm --network none --read-only --cap-drop ALL --user "$uid:18001" \
            -v "$path:$path:ro" --entrypoint python3 "$ref" -B -c '
import os, sys, uuid
try:
    base = sys.argv[1]
    with os.scandir(base):
        pass
    if not os.access(base, os.X_OK):
        sys.exit("无法遍历书库目录")
    if sys.argv[2] != "true":
        with open(os.path.join(base, ".audiobook-root"), "rb") as source:
            uuid.UUID(source.read(41).decode().strip())
except (OSError, ValueError) as error:
    sys.exit(str(error))
' "$path" "$create" || die "容器 UID $uid 无法读取书库或 UUID 标记：$path。请检查权限和挂载，原文件未修改。"
    done
    # Do not write a marker into a directory that the services cannot access.
    if [[ $create == true ]]; then
        (set -o noclobber; umask 0222; cat /proc/sys/kernel/random/uuid >"$stamp") ||
            die "无法创建 $stamp，请在宿主机为书库根目录准备有效的 UUID 标记"
    fi
}
ensure_project_free() {
    local ids found volume
    ids=$(docker ps -aq --filter "label=com.docker.compose.project=$project")
    [[ -z $ids ]] || die "已存在同名 Compose 项目 $project，不会接管或覆盖。可用 --name 指定新项目名。"
    found=$(docker volume ls -q)
    for volume in "${volumes[@]}"; do
        if grep -Fxq "${project}_$volume" <<<"$found"; then
            die "发现已有数据卷 ${project}_$volume，请在原目录管理或使用 --name 创建独立实例。"
        fi
    done
}
check_owner() {
    local id path ids
    ids=$(docker ps -aq --filter "label=com.docker.compose.project=$project")
    for id in $ids; do
        path=$(docker inspect -f '{{ index .Config.Labels "com.docker.compose.project.working_dir" }}' "$id")
        [[ $path == "$dir" ]] || die "同名项目由其他目录管理：$path"
    done
}
ensure_fresh_dir() {
    local entry
    [[ ! -e $dir || -d $dir ]] || die "安装路径不是目录：$dir"
    if [[ -d $dir ]]; then
        shopt -s nullglob dotglob
        for entry in "$dir"/*; do
            if [[ $entry != "$dir/library" && $entry != "$dir/backups" ]]; then
                die "安装目录非空，不会覆盖：$dir。请用 --dir 指定独立目录。"
            fi
            [[ -d $entry && ! -L $entry ]] || die "安装目录内存在不受支持的文件：$entry"
        done
        shopt -u nullglob dotglob
    fi
}
# Port testing uses the target host's network, without installing host Python.
check_port() {
    docker run --rm --network host --cap-drop ALL --cap-add NET_BIND_SERVICE --read-only --entrypoint python3 "$1" -B -c '
import socket, sys
with socket.socket() as sock:
    sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    try:
        sock.bind((sys.argv[1], int(sys.argv[2])))
    except OSError as error:
        sys.exit(str(error))
' "$bind" "$port" || die "无法监听 $bind:$port，请检查地址或换一个端口"
}

get_file() { curl -fsSL --retry 2 --connect-timeout 10 --max-time 1200 "$1" -o "$2"; }
load_archive() {
    local path=$1 checksum=$2 digest actual
    [[ -f $path && -f $checksum ]] || die "找不到镜像包或 SHA-256 校验文件：$path"
    read -r digest _ <"$checksum" || [[ -n $digest ]] || die '缺少镜像校验码'
    [[ $digest =~ ^[0-9a-f]{64}$ ]] || die '镜像摘要的格式不正确'
    actual=$(sha256sum <"$path")
    [[ ${actual%% *} == "$digest" ]] || die '镜像校验失败，未导入文件'
    docker image load --input "$path" >"$work/loaded"
    loaded=$(sed -n 's/^Loaded image: //p' "$work/loaded")
    valid_image "$loaded" || die '需要只含一个带标签应用镜像的 Docker 归档'
}
release_fallback() {
    local asset="audnext-linux-$arch.tar.gz" base="$repo/releases/download/$version" loaded
    note '镜像仓库不可用，正在下载 GitHub Release 镜像并校验 SHA-256…'
    if ! get_file "$base/$asset.sha256" "$work/checksum" || ! get_file "$base/$asset" "$work/$asset"; then
        die "下载失败，请检查网络和正式版 $version 是否存在"
    fi
    load_archive "$work/$asset" "$work/checksum"
    [[ $loaded == "$registry:sha-"*"-${arch}" && $loaded != *[[:space:]]* ]] || die '发布镜像名不正确'
    [[ $(docker image inspect --format '{{index .Config.Labels "org.opencontainers.image.revision"}}' "$loaded") == "$(cut -d- -f2 <<<"${loaded##*:}")" ]] ||
        die '镜像提交号与发布记录不符'
    docker image tag "$loaded" "$image"
}

resolve_image() {
    local url actual loaded revision
    if [[ -n $archive ]]; then
        note "正在校验并导入本地镜像：$archive"
        load_archive "$archive" "$archive.sha256"
        image=$loaded
    fi
    if [[ -z $image ]]; then
        if [[ -z $version ]]; then
            url=$(curl -fsSL --retry 2 --connect-timeout 10 --max-time 45 -o /dev/null -w '%{url_effective}' "$repo/releases/latest") ||
                die '无法查询 GitHub 正式版，请检查网络，或使用 --version 指定版本'
            version=${url##*/}
            # The first commit with the installer can reach main before its
            # release tag. v0.2.0 and earlier did not ship the Compose bundle.
            if [[ $version =~ ^v0\.[01]\.[0-9]+$ || $version == v0.2.0 ]]; then
                if [[ $command_name == update && $current_image == audnext-preview:* ]]; then
                    note '支持安装器的正式版尚未发布，当前预览版保持不变。'
                    exit 0
                fi
                note '当前正式版尚不含安装器，正在获取通过镜像构建检查的最新版本…'
                docker pull --platform "$platform" "$registry:latest" || die '请检查最新镜像是否已发布'
                revision=$(docker image inspect --format '{{index .Config.Labels "org.opencontainers.image.revision"}}' "$registry:latest")
                [[ $revision =~ ^[a-f0-9]{40}$ ]] || die '无法确定镜像版本'
                image=$registry:sha-$revision
                docker image tag "$registry:latest" "$image"
                version=
            fi
        fi
        if [[ -z $image ]]; then
            [[ $version =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || die '无法识别最新正式版'
            image=$registry:$version
        fi
    fi
    note "准备镜像 $image（$platform）"
    if ! docker image inspect "$image" >/dev/null 2>&1; then
        if ! docker pull --platform "$platform" "$image"; then
            [[ -n $version ]] || die "无法下载指定的镜像：$image"
            release_fallback
        fi
    fi
    actual=$(docker image inspect --format '{{.Os}}/{{.Architecture}}' "$image")
    [[ $actual == "$platform" ]] || die "镜像架构为 $actual，主机为 $platform"
    # Configuration is part of the same image. No checkout, host Python or
    # unversioned download of compose.yaml is required.
    if ! docker run --rm --network none --read-only --entrypoint cat "$image" /opt/audiobook/compose.yaml >"$work/compose.yaml" ||
            ! grep -q 'AB_LIBRARY_TARGET' "$work/compose.yaml"; then
        die "镜像 $image 尚不支持一键安装，请使用包含管理脚本的版本"
    fi
    docker run --rm --network none --read-only --entrypoint cat "$image" /opt/audiobook/deploy/postgresql.conf >"$work/postgresql.conf"
    [[ -s $work/postgresql.conf ]] || die '镜像缺少 PostgreSQL 配置'
    if ! docker image inspect postgres:17 >/dev/null 2>&1; then
        note '正在下载 PostgreSQL 17 数据库镜像…'
        docker pull --platform "$platform" postgres:17
    fi
}

# Store all installer keys in one atomic replacement. Preserve customized
# settings (e.g. scan limits) and Compose overrides when editing a mount.
write_env() {
    local temporary file_list=compose.yaml
    temporary=$(mktemp "$dir/.env.XXXXXXXX")
    {
        printf "COMPOSE_PROJECT_NAME='%s'\n" "$project"
        if [[ -f $dir/compose.data.yaml ]]; then
            if [[ -f $dir/compose.override.yaml ]]; then file_list+=:compose.override.yaml; fi
            printf "COMPOSE_FILE='%s:compose.data.yaml'\n" "$file_list"
        fi
        printf "AUDNEXT_IMAGE='%s'\n" "$current_image"
        printf "AB_WEB_BIND='%s'\nAB_WEB_PORT='%s'\n" "$current_bind" "$current_port"
        printf "AB_PUBLIC_ORIGIN='%s'\nAB_HTTP_ONLY='1'\n" "$current_site"
        printf "AB_LIBRARY_DIR='%s'\nAB_LIBRARY_TARGET='%s'\n" "$current_library" "$current_library"
        if [[ -f $dir/.env ]]; then
            sed -E '/^(COMPOSE_PROJECT_NAME|COMPOSE_FILE|AUDNEXT_IMAGE|AB_WEB_BIND|AB_WEB_PORT|AB_PUBLIC_ORIGIN|AB_HTTP_ONLY|AB_LIBRARY_DIR|AB_LIBRARY_TARGET)=/d' "$dir/.env"
        fi
    } >"$temporary"
    mv -f -- "$temporary" "$dir/.env"
}
read_settings() {
    local line value key target='' http=''
    current_image='' current_port='' current_library='' current_site='' current_bind=''
    while IFS= read -r line || [[ -n $line ]]; do
        key=${line%%=*}
        value=${line#*=}
        value=${value#\'}
        value=${value%\'}
        case "$key" in
            AUDNEXT_IMAGE) current_image=$value ;;
            AB_WEB_BIND) current_bind=$value ;;
            AB_WEB_PORT) current_port=$value ;;
            AB_PUBLIC_ORIGIN) current_site=$value ;;
            AB_HTTP_ONLY) http=$value ;;
            AB_LIBRARY_DIR) current_library=$value ;;
            AB_LIBRARY_TARGET) target=$value ;;
        esac
    done <"${1:-$dir/.env}"
    if ! valid_port "$current_port" || ! valid_bind "$current_bind" || ! valid_site "$current_site" ||
        ! valid_image "$current_image" || [[ $http != 1 || $current_library != /* || $current_library != "$target" ]]; then
        die "请检查 $dir/.env 的端口、地址、镜像和书库配置"
    fi
}
bundle() {
    mkdir -p -- "$dir/deploy/docker"
    install -m 0644 "$work/postgresql.conf" "$dir/deploy/postgresql.conf"
    install -m 0600 "$work/compose.yaml" "$dir/compose.yaml"
}
launcher() {
    # The positional parameters belong to the generated launcher.
    # shellcheck disable=SC2016
    printf '#!/usr/bin/env bash\nexec bash %q "${1:-menu}" --dir %q "${@:2}"\n' "$manager" "$dir"
}
launchers() {
    local path
    [[ $project == audnext && $EUID == 0 ]] || return 0
    launcher >"$work/launch"
    for path in /usr/local/bin/audnext /usr/local/bin/audnext-manager; do
        if [[ -e $path || -L $path ]]; then
            if [[ -L $path || ! -f $path ]] || ! cmp -s "$path" "$work/launch"; then continue; fi
        fi
        if [[ $1 == install ]]; then
            install -Dm 0755 "$work/launch" "$path"
        elif [[ -f $path ]]; then
            rm -f -- "$path"
        fi
    done
}
management_hint() {
    if [[ $project == audnext && -x /usr/local/bin/audnext ]] && launcher | cmp -s - /usr/local/bin/audnext; then
        note '  管理菜单    sudo audnext   或   sudo audnext-manager'
    else
        printf '  管理菜单    sudo bash %q menu --dir %q\n' "$manager" "$dir"
    fi
}
show_paths() {
    printf '  安装目录    %s\n  书库目录    %s\n  容器内路径  %s（只读）\n' "$dir" "$current_library" "$current_library"
}
show_access() {
    local lan public
    printf '  镜像        %s\n' "$current_image"
    if [[ -n $current_site ]]; then
        printf '  访问地址    %s/\n  HTTP 监听   %s:%s\n' "$current_site" "$current_bind" "$current_port"
    elif [[ $current_bind == 0.0.0.0 ]]; then
        read -r lan _ <<<"$(hostname -I 2>/dev/null || true)"
        if valid_bind "$lan"; then printf '  局域网地址  http://%s:%s/\n' "$lan" "$current_port"; fi
        public=$(curl -4fsS --connect-timeout 2 --max-time 4 https://api.ipify.org 2>/dev/null || true)
        if valid_bind "$public"; then printf '  公网地址    http://%s:%s/（需网络放行）\n' "$public" "$current_port"
        else printf '  访问地址    http://<服务器IP>:%s/\n' "$current_port"; fi
    else
        printf '  访问地址    http://%s:%s/\n' "$current_bind" "$current_port"
    fi
    show_paths
    management_hint
}
up() {
    local host=$current_bind
    if ! compose config -q || ! compose up --no-build -d --wait --wait-timeout "$timeout_seconds"; then
        compose ps -a >&2 || true
        note '启动未就绪。请检查 prepare、migrate 和其他服务日志，配置及数据已保留。' >&2
        return 1
    fi
    [[ $host != 0.0.0.0 ]] || host=127.0.0.1
    if ! curl -fsS --noproxy '*' --max-time 10 "http://$host:$current_port/api/v1/site" >"$work/site.json"; then
        note '容器已就绪，但宿主机访问检查失败，请检查端口映射。' >&2
        return 1
    fi
}
install_instance() {
    ensure_project_free
    heading '安装 Audnext'
    if [[ $interactive == true && $port_given == false ]]; then prompt_port; fi
    if ! valid_port "$port" || ! valid_bind "$bind"; then die '端口或监听地址无效'; fi
    valid_site "$site" || die '站点地址应为 https://域名（可带非默认端口，不含路径）'
    choose_library
    printf '\n  端口        %s\n  安装目录    %s\n  书库目录    %s\n\n' "$port" "$dir" "$library"
    resolve_image
    check_port "$image"
    (umask 022; mkdir -p -- "$dir")
    lock_dir
    ensure_fresh_dir
    ensure_project_free
    prepare_library "$library" "$image"
    current_image=$image current_port=$port current_bind=$bind current_site=$site current_library=$library
    bundle
    write_env
    install -m 0700 "$script" "$manager"
    date -u '+%Y-%m-%d %H:%M:%S UTC' >"$dir/.installed-at"
    printf '%s\n' "$project" >"$marker"
    launchers install
    note '正在启动数据库和应用，首次初始化可能需要几分钟…'
    if ! up; then
        management_hint
        die '排除故障后可使用菜单 6 重新启动，无需重装。'
    fi
    if [[ $interactive == true && -n $green ]]; then printf '\033[H\033[2J'; fi
    heading 'Audnext 安装成功！'
    show_access
    if grep -q '"setup_required":true' "$work/site.json"; then
        note '  首次使用    请立即打开网页创建管理员，完成前任何可访问页面的人都能创建首个账号。'
    fi
    note '  添加书籍    将有声书放入上面的书库目录，在「管理后台 → 扫描入库」绑定并扫描。'
    note '  网络提示    直连使用 HTTP。公网访问请自行配置 HTTPS 反向代理。'
}

if [[ $command_name == install ]]; then ensure_fresh_dir; fi
check_docker
if [[ $command_name == install ]]; then install_instance; exit; fi
[[ -f $dir/.env && -f $dir/compose.yaml && -f $dir/deploy/postgresql.conf ]] || die '安装文件不完整，请检查安装目录'
lock_dir
check_owner
read_settings

is_running() {
    local services
    services=$(compose ps --services --status running) || die '无法读取服务状态'
    [[ -n $services ]]
}

apply_configuration() {
    local was_running=false
    if is_running; then was_running=true; fi
    cp -- "$dir/.env" "$work/env.previous"
    write_env
    if compose config -q && { [[ $was_running == false ]] || up; }; then
        if [[ $was_running == false ]]; then note '配置已保存，下次启动时生效。'; fi
        return 0
    fi
    note '应用失败，正在恢复之前的配置。'
    cp -- "$work/env.previous" "$dir/.env"
    read_settings
    if [[ $was_running == true ]]; then up || die '原配置已还原，请检查容器日志和挂载。'; fi
    die '未应用本次修改。'
}
change_library() {
    local choice
    heading '书库目录'
    show_paths
    if [[ $library_given == false ]]; then
        if [[ $interactive == false ]]; then return 0; fi
        read -r -p '1、更改目录   0、返回 [0]：' choice || return 0
        [[ $choice == 1 ]] || return 0
    fi
    choose_library
    if [[ $library == "$current_library" ]]; then note '书库路径没有变化。'; return 0; fi
    printf '  新书库目录  %s\n' "$library"
    note '只切换只读挂载，不会移动或删除文件。旧目录中的书籍将无法播放，切回原目录可恢复。'
    note '已有书库绑定不会自动替换，请到「扫描入库」绑定新目录。'
    if [[ $interactive == true ]] && ! ask '是否确认更换书库目录？'; then note '已取消。'; return 0; fi
    prepare_library "$library" "$current_image"
    current_library=$library
    apply_configuration
    heading '书库目录已更新'
    show_paths
}
configure() {
    local input
    heading '访问设置'
    if [[ $port_given == false ]]; then
        port=$current_port
        if [[ $interactive == true ]]; then prompt_port; fi
    fi
    if [[ $bind_given == false ]]; then
        bind=$current_bind
        if [[ $interactive == true ]]; then
            read -r -p "监听 IPv4 地址 [$bind]：" input || return 0
            bind=${input:-$bind}
        fi
    fi
    if [[ $site_given == false ]]; then
        site=$current_site
        if [[ $interactive == true ]]; then
            read -r -p "反代站点地址（输入 - 清空）[${site:-跟随请求}]：" input || return 0
            site=${input:-$site}
            if [[ $site == - ]]; then site=''; fi
        fi
    fi
    if ! valid_port "$port" || ! valid_bind "$bind" || ! valid_site "$site"; then
        die '请检查端口、IPv4 地址或 HTTPS 站点地址'
    fi
    if [[ $port != "$current_port" ]]; then check_port "$current_image"; fi
    current_port=$port current_bind=$bind current_site=$site
    apply_configuration
    show_access
}
password() {
    if [[ $interactive == true && -z $account ]]; then
        read -r -p '需要重设密码的账号 [admin]：' account || return 0
    fi
    account=${account:-admin}
    [[ $account != *[[:cntrl:]]* ]] || die '账号无效'
    note '请在登录页选择「忘记密码」，使用以下一次性恢复码，30 分钟内有效。'
    compose run --rm --no-deps -T admin account-reset "$account"
}
status() {
    heading 'Audnext 运行状态'
    printf '  实例        %s\n' "$project"
    if [[ -r $dir/.installed-at ]]; then printf '  安装时间    %s\n' "$(cat "$dir/.installed-at")"; fi
    show_access
    printf '\n'
    compose ps -a
}


# A restore gets a new set of volumes. The previous set is kept untouched
# until the entire replacement has started and passed its health checks.
volume_prefix() {
    local prefix=$project
    if [[ -f $dir/compose.data.yaml ]]; then
        read -r _ prefix <"$dir/compose.data.yaml"
        [[ $prefix =~ ^${project}_restore_[a-z0-9]+$ ]] || die '恢复卷标识无效'
    fi
    printf '%s\n' "$prefix"
}
check_volumes() {
    local prefix=$1 key label other id
    compose config --format json | docker run --rm -i --network none --read-only \
        --entrypoint python3 "$current_image" -B -c '
import json, sys
settings = json.load(sys.stdin)
prefix, library, *volumes = sys.argv[1:]
for name in volumes:
    if settings["volumes"].get(name, {}).get("name") != prefix + "_" + name:
        sys.exit("自定义卷不支持自动备份或卸载：" + name)
for name in ("db", "prepare", "worker", "api", "edge"):
    for mount in settings["services"][name].get("volumes", []):
        if mount["type"] == "bind" and not mount.get("read_only"):
            sys.exit("自定义可写挂载需要单独备份：" + mount["target"])
        if mount["type"] == "volume" and mount.get("source") not in volumes:
            sys.exit("检测到未知数据卷：" + mount["target"])
' "$prefix" "$current_library" "${volumes[@]}"
    for key in "${volumes[@]}"; do
        label=$(docker volume inspect -f '{{ index .Labels "com.docker.compose.project" }}:{{ index .Labels "com.docker.compose.volume" }}' "${prefix}_$key")
        [[ $label == "$project:$key" ]] || die "卷归属不符：${prefix}_$key"
        other=$(docker ps -aq --filter "volume=${prefix}_$key")
        for id in $other; do
            [[ $(docker inspect -f '{{index .Config.Labels "com.docker.compose.project"}}' "$id") == "$project" ]] ||
                die "卷被其他实例引用：${prefix}_$key"
        done
    done
}
save_configuration() {
    local dest=$1
    cp -- "$dir/.env" "$dir/compose.yaml" "$dir/deploy/postgresql.conf" "$dest/"
    if [[ -f $dir/compose.override.yaml ]]; then cp -- "$dir/compose.override.yaml" "$dest/"; fi
}
restore_configuration() {
    local source=$1
    install -m 0600 "$source/.env" "$dir/.env"
    install -m 0600 "$source/compose.yaml" "$dir/compose.yaml"
    install -m 0644 "$source/postgresql.conf" "$dir/deploy/postgresql.conf"
    if [[ -f $source/compose.override.yaml ]]; then
        install -m 0600 "$source/compose.override.yaml" "$dir/compose.override.yaml"
    else
        rm -f -- "$dir/compose.override.yaml"
    fi
}
backup_data() {
    local mode=$1 prefix key partial
    prefix=$(volume_prefix)
    check_volumes "$prefix"
    backup_dir=${backup_dir:-$dir/backups}
    [[ $backup_dir == /* ]] || die '请指定备份目录的绝对路径'
    backup_dir=$(realpath -m -- "$backup_dir")
    [[ "$backup_dir/" != "$current_library/"* ]] || die '备份目录不能位于原始书库中'
    mkdir -p -- "$backup_dir"
    partial=$(mktemp -d "$backup_dir/.incomplete.XXXXXXXX")
    save_configuration "$partial"
    printf '%s\n' "$project" >"$partial/PROJECT"
    note '准备一致性备份。备份包含数据库、媒体、密钥和配置，请另外备份书库原音频及 .audiobook-root。'
    if is_running; then
        resume_previous=true
        compose stop
    fi
    for key in "${volumes[@]}"; do
        printf '  备份 %s\n' "$key"
        docker run --rm --read-only --network none --mount "type=volume,src=${prefix}_$key,dst=/data,readonly" \
            --entrypoint tar "$current_image" --numeric-owner -cpf - -C /data . >"$partial/$key.tar"
    done
    (cd "$partial" && sha256sum -- .env PROJECT *.yaml postgresql.conf *.tar >SHA256SUMS)
    snapshot="$backup_dir/$(date '+%Y%m%d-%H%M%S')-${partial##*.}"
    mv -T -- "$partial" "$snapshot"
    note "备份已保存：$snapshot"
    if [[ $mode == resume && $resume_previous == true ]]; then
        resume_previous=false
        up
    fi
}
verify_backup() {
    local source=$1 key
    [[ -d $source && -f $source/SHA256SUMS && -f $source/PROJECT ]] || die '备份目录不完整'
    local -a files=(.env PROJECT compose.yaml postgresql.conf)
    if [[ -f $source/compose.override.yaml ]]; then files+=(compose.override.yaml); fi
    for key in "${volumes[@]}"; do files+=("$key.tar"); done
    for key in "${files[@]}"; do
        [[ -f $source/$key && ! -L $source/$key ]] || die "备份文件无效：$key"
    done
    (cd "$source" && sha256sum "${files[@]}") | sort >"$work/actual"
    sort -- "$source/SHA256SUMS" >"$work/expected"
    cmp -s "$work/actual" "$work/expected" || die '备份校验失败，原实例未修改'
    [[ $(cat "$source/PROJECT") == "$project" ]] || die '备份的项目名不匹配'
}
stage_restore() {
    local source=$1 prefix key name
    prefix="${project}_restore_$(tr -d - </proc/sys/kernel/random/uuid)"
    printf '# %s\nvolumes:\n' "$prefix" >"$work/compose.data.yaml"
    for key in "${volumes[@]}"; do
        name="${prefix}_$key"
        docker volume create --label "com.docker.compose.project=$project" --label "com.docker.compose.volume=$key" \
            --label "io.audnext.restore=$dir" "$name" >/dev/null
        printf '  %s:\n    external: true\n    name: %s\n' "$key" "$name" >>"$work/compose.data.yaml"
        docker run --rm -i --network none --read-only --mount "type=volume,src=$name,dst=/data" \
            --entrypoint tar "$current_image" --numeric-owner -xpf - -C /data <"$source/$key.tar"
    done
}
restore_data() {
    local path=$restore_from old
    if [[ -z $path && $interactive == true ]]; then
        printf '默认备份位置：%s/backups/\n' "$dir"
        IFS= read -r -p '请输入可信备份的完整目录：' path || return 0
    fi
    [[ $path == /* ]] || die '请使用 --from 指定可信备份的绝对路径'
    verify_backup "$path"
    (
        read_settings "$path/.env"
        [[ -d $current_library && -f $current_library/.audiobook-root ]] || die "请先恢复书库和目录标记：$current_library"
        docker image inspect "$current_image" >/dev/null 2>&1 || docker pull --platform "$platform" "$current_image"
    )
    old=$(volume_prefix)
    check_volumes "$old"
    ask '将恢复备份时的配置、数据库和媒体卷，并保留现有数据卷。继续？' || { note '已取消。'; return 0; }
    mkdir "$work/previous"
    save_configuration "$work/previous"
    if [[ -f $dir/compose.data.yaml ]]; then cp "$dir/compose.data.yaml" "$work/previous/"; fi
    stage_restore "$path"
    compose down
    restore_configuration "$path"
    install -m 0600 "$work/compose.data.yaml" "$dir/compose.data.yaml"
    read_settings
    write_env
    if up; then
        note "恢复完成，原数据卷保留为 ${old}_*。请检查书库路径和播放。"
        show_access
    else
        note '恢复后的服务未就绪，正在切回原有数据。'
        compose down || true
        restore_configuration "$work/previous"
        if [[ -f $work/previous/compose.data.yaml ]]; then
            cp -- "$work/previous/compose.data.yaml" "$dir/compose.data.yaml"
        else
            rm -f -- "$dir/compose.data.yaml"
        fi
        read_settings
        up || die '请检查原实例日志。'
        die '恢复失败，原实例已重新启动。'
    fi
}

update_instance() {
    if [[ -z $image && -z $version && -z $archive && $current_image != "$registry":v* &&
          $current_image != "$registry":sha-* && $current_image != audnext-preview:* ]]; then
        die '此实例使用自定义镜像。请用 update --image 指定新镜像，或用 --version 切换到正式版。'
    fi
    resolve_image
    if [[ $image == "$current_image" ]]; then
        note "当前已是目标版本：$image"
        return 0
    fi
    [[ -d $current_library && -f $current_library/.audiobook-root ]] ||
        die "书库或标记不可用，未更新。请检查挂载：$current_library"
    prepare_library "$current_library" "$image"
    heading '更新 Audnext'
    printf '  当前镜像  %s\n  目标镜像  %s\n' "$current_image" "$image"
    backup_data hold
    current_image=$image
    bundle
    write_env
    resume_previous=false
    if up; then
        note "更新完成。升级前的完整备份：$snapshot"
    else
        note '更新未就绪，将从升级前的备份恢复。'
        restore_from=$snapshot
        yes=true
        interactive=false
        restore_data
        die '本次更新未完成，已还原原版本。'
    fi
}
script_update() {
    get_file "$raw" "$work/audnext.sh"
    bash -n "$work/audnext.sh"
    grep -q 'Audnext installer and manager' "$work/audnext.sh" || die '下载内容不符合管理脚本格式'
    if cmp -s "$work/audnext.sh" "$manager"; then note '已是最新管理脚本。'; return 0; fi
    install -m 0700 "$work/audnext.sh" "$manager.new"
    mv -f -- "$manager.new" "$manager"
    launchers install
    note '管理脚本已更新。请退出后重新进入管理菜单。'
}
schedule_file=/etc/cron.d/audnext-$project
schedule_owner="# Audnext: $dir"
check_schedule() {
    if [[ -e $schedule_file || -L $schedule_file ]]; then
        [[ -f $schedule_file && ! -L $schedule_file && $(head -1 "$schedule_file") == "$schedule_owner" ]] ||
            die "已有其他任务使用 $schedule_file"
    fi
}
schedule() {
    local answer at minute hour
    [[ $interactive == true ]] || die '请在交互菜单设置定时更新'
    [[ $EUID == 0 && -d /etc/cron.d ]] || die '需要 root 权限和支持 /etc/cron.d 的 cron 服务'
    check_schedule
    heading '定时更新'
    if [[ -f $schedule_file ]]; then cat "$schedule_file"; else note '尚未启用。'; fi
    read -r -p '1、每天检查正式版并更新   2、关闭定时更新   0、返回 [0]：' answer || return 0
    case "$answer" in
        1)
            [[ $current_image == "$registry":v* ]] || die '自定义镜像请手动更新'
            [[ $dir =~ ^[a-zA-Z0-9/_.-]+$ ]] || die '定时更新需要不含空格和特殊字符的安装目录'
            read -r -p '执行时间，使用服务器本地时间 [03:30]：' at || return 0
            at=${at:-03:30}
            [[ $at =~ ^([01][0-9]|2[0-3]):([0-5][0-9])$ ]] || die '请使用 HH:MM 格式'
            hour=${BASH_REMATCH[1]} minute=${BASH_REMATCH[2]}
            ask '发现新版本将停机并在本机备份后更新。需要定期清理旧备份。确认启用？' || return 0
            printf '%s\nPATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin\n%s %s * * * root /bin/bash %s update --dir %s --non-interactive\n' \
                "$schedule_owner" "$minute" "$hour" "$manager" "$dir" >"$work/cron"
            install -m 0644 "$work/cron" "$schedule_file"
            note "已设置每天 $at 检查更新。请确保 cron 服务正在运行。" ;;
        2) rm -f -- "$schedule_file"; note '定时更新已关闭。' ;;
    esac
}
uninstall() {
    local choice answer prefix key
    heading '卸载 Audnext'
    show_paths
    if [[ $purge == false && $interactive == true ]]; then
        read -r -p '1、移除容器，保留配置和数据  2、彻底卸载  0、取消 [0]：' choice || return 0
        case "$choice" in 1) yes=true ;; 2) purge=true ;; *) return 0 ;; esac
    fi
    if [[ $purge == true ]]; then
        prefix=$(volume_prefix)
        check_volumes "$prefix"
        note "将删除当前实例 $project 的数据库、应用媒体、密钥、配置和管理工具。"
        note '书库原音频、独立备份和此前恢复保留的旧数据卷不会被删除。'
        if [[ $interactive == true ]]; then
            read -r -p "请输入完整项目名 $project 确认删除：" answer || return 0
            confirm=$answer
        fi
        [[ $confirm == "$project" ]] || die '确认的项目名不匹配，操作已取消'
    elif [[ $yes != true ]]; then
        die '移除容器需要 --yes。配置和数据卷将保留。'
    fi
    check_schedule
    compose down
    if [[ -f $schedule_file ]]; then rm -f -- "$schedule_file"; fi
    if [[ $purge == false ]]; then
        note '容器已移除。配置、书库和数据均保留，用 start 即可恢复。'
        return 0
    fi
    for key in "${volumes[@]}"; do docker volume rm "${prefix}_$key" >/dev/null; done
    launchers remove
    # Do not recursively delete the installation directory. The default
    # library, original audio, backups and user-managed files can live here.
    rm -f -- "$marker" "$manager" "$dir/.installed-at" "$dir/.env" "$dir/compose.yaml" \
        "$dir/compose.data.yaml" "$dir/deploy/postgresql.conf"
    rmdir -- "$dir/deploy/docker" "$dir/deploy" "$dir" 2>/dev/null || true
    note 'Audnext 已卸载，书库、备份和自定义文件已保留。'
}
case "$command_name" in
    status) status ;;
    start) up; show_access ;;
    stop) compose stop; note '已停止 Audnext。' ;;
    restart) compose stop; up; note '已重启 Audnext。' ;;
    logs) compose logs --tail=100 ;;
    password) password ;;
    library) change_library ;;
    configure) configure ;;
    backup) backup_data resume ;;
    restore) restore_data ;;
    update) update_instance ;;
    script-update) script_update ;;
    schedule) schedule ;;
    uninstall) uninstall ;;
    remove-container)
        if ask '删除容器并保留数据和配置？'; then compose down; fi ;;
    shell)
        read -r -p '请选择服务 api / worker / edge / db [api]：' target || exit 0
        target=${target:-api}
        case "$target" in
            api|worker|edge|db) compose exec "$target" sh ;;
            *) die '不支持的服务' ;;
        esac ;;
esac
