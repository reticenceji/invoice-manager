#!/usr/bin/env bash
# 发票报销管家 · Linux / macOS 启动脚本
#
# 用法：
#   ./start.sh                     # 启动并在浏览器中打开
#   INVOICE_NO_OPEN=1 ./start.sh   # 不自动打开浏览器
#   INVOICE_PORT=9000 ./start.sh   # 临时换端口
#   INVOICE_NODE=/path/to/node ./start.sh
#
# 其余配置见 config.json（可从 config.example.json 复制）。

set -u

APP_DIR="$(cd -P -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)" || {
  echo "无法定位程序目录。" >&2
  exit 1
}
cd "$APP_DIR" || {
  echo "无法进入程序目录：$APP_DIR" >&2
  exit 1
}

# 出错时如果是在终端里运行，停一下再退出，避免双击后窗口一闪而过。
pause() {
  if [ -t 0 ] && [ -t 1 ]; then
    printf '按回车键退出…'
    read -r _ || true
  fi
}

die() {
  printf '\n[启动失败] %s\n' "$*" >&2
  pause
  exit 1
}

# 在 <base>/<版本>/<suffix> 形式的多版本目录中挑一个可执行的 node。
# 优先按版本号排序取最新（v22.13 > v22.9 > v9），不支持 sort -V 时退回字符串排序。
pick_node_from() {
  local base="$1" suffix="$2" dir
  local -a paths=()
  [ -d "$base" ] || return 1
  for dir in "$base"/*; do
    if [ -x "$dir/$suffix" ]; then
      paths+=("$dir/$suffix")
    fi
  done
  [ "${#paths[@]}" -gt 0 ] || return 1
  if sort -V </dev/null >/dev/null 2>&1; then
    printf '%s\n' "${paths[@]}" | sort -V | tail -n 1
  else
    printf '%s\n' "${paths[@]}" | sort | tail -n 1
  fi
}

find_node() {
  local candidate

  if [ -n "${INVOICE_NODE:-}" ]; then
    [ -x "$INVOICE_NODE" ] || die "INVOICE_NODE 指向的文件不存在或不可执行：$INVOICE_NODE"
    printf '%s\n' "$INVOICE_NODE"
    return 0
  fi

  # 1. PATH 中的 node
  if candidate="$(command -v node 2>/dev/null)" && [ -n "$candidate" ] && [ -x "$candidate" ]; then
    printf '%s\n' "$candidate"
    return 0
  fi

  # 2. 常见安装位置
  for candidate in \
    /usr/local/bin/node \
    /usr/bin/node \
    /bin/node \
    /snap/bin/node \
    /opt/homebrew/bin/node \
    "$HOME/.local/bin/node" \
    "$HOME/.volta/bin/node"; do
    if [ -x "$candidate" ]; then
      printf '%s\n' "$candidate"
      return 0
    fi
  done

  # 3. nvm
  if candidate="$(pick_node_from "$HOME/.nvm/versions/node" "bin/node")"; then
    printf '%s\n' "$candidate"
    return 0
  fi

  # 4. fnm
  if candidate="$(pick_node_from "$HOME/.local/share/fnm/node-versions" "installation/bin/node")"; then
    printf '%s\n' "$candidate"
    return 0
  fi

  # 5. DeepSeek Harness 自带的 Node 运行时（本机未单独安装 Node 时使用）
  if candidate="$(pick_node_from "$HOME/.dsh/dsh-runtimes" "dependencies/node/bin/node")"; then
    printf '%s\n' "$candidate"
    return 0
  fi

  return 1
}

NODE="$(find_node)" || NODE=""
if [ -z "$NODE" ]; then
  die "未找到 Node.js。请安装 Node.js 22.13 或更高版本（https://nodejs.org），
或设置 INVOICE_NODE 指向 node 可执行文件，例如：
  INVOICE_NODE=\"\$HOME/.nvm/versions/node/v22.13.0/bin/node\" ./start.sh"
fi

VERSION_TEXT="$("$NODE" --version 2>/dev/null)" || die "无法运行 Node：$NODE"
MAJOR=0
MINOR=0
if [[ "$VERSION_TEXT" =~ ^v([0-9]+)\.([0-9]+) ]]; then
  MAJOR=$((10#${BASH_REMATCH[1]}))
  MINOR=$((10#${BASH_REMATCH[2]}))
fi
if [ "$MAJOR" -lt 22 ] || { [ "$MAJOR" -eq 22 ] && [ "$MINOR" -lt 13 ]; }; then
  die "Node.js 版本过低（${VERSION_TEXT:-未知}），需要 22.13 或更高版本。
当前使用的 Node：$NODE"
fi

printf '使用 Node：%s（%s）\n\n' "$NODE" "$VERSION_TEXT"

# 后台运行并转发信号，这样 kill 脚本进程时服务也会优雅关闭，不会留下占用端口的子进程。
CHILD=""
STOP_SIGNAL=""
forward_signal() {
  STOP_SIGNAL="$1"
  if [ -n "$CHILD" ] && kill -0 "$CHILD" 2>/dev/null; then
    kill -"$1" "$CHILD" 2>/dev/null || true
  fi
}
trap 'forward_signal TERM' TERM
trap 'forward_signal INT' INT
trap 'forward_signal HUP' HUP

"$NODE" --disable-warning=ExperimentalWarning server.mjs "$@" &
CHILD=$!

# 信号恰好在启动瞬间到达时，补发一次。
[ -n "$STOP_SIGNAL" ] && forward_signal "$STOP_SIGNAL"

STATUS=0
while :; do
  wait "$CHILD"
  STATUS=$?
  # 被信号打断时 wait 会立即返回，但子进程可能还在退出中，继续等它。
  kill -0 "$CHILD" 2>/dev/null || break
done

# 130 = Ctrl+C，129 = 关闭终端（SIGHUP），都属于正常停止，不再等待回车。
if [ "$STATUS" -ne 0 ] && [ "$STATUS" -ne 129 ] && [ "$STATUS" -ne 130 ]; then
  printf '\n程序已退出（退出码 %s）。\n' "$STATUS" >&2
  pause
fi
exit "$STATUS"
