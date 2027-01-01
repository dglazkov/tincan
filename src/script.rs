//! Single-source versioned POSIX `/bin/sh` helper script (`tincan.sh`), changelog,
//! HTTP handlers for `GET /tincan.sh` and `GET /tincan.sh/changelog`, and router middleware
//! stamping `X-TinCan-Script-Version` on every response.

use axum::body::Body;
use axum::extract::Request;
use axum::http::{header, HeaderName, HeaderValue, Method, Response, StatusCode};
use axum::middleware::Next;

use crate::errors::{apply_security_headers, request_origin};

/// Canonical version of Tin Can's helper script (`tincan.sh`), stamped on every HTTP response.
pub const SCRIPT_VERSION: &str = "2027-01-01.1";

/// HTTP header name carrying [`SCRIPT_VERSION`].
pub const SCRIPT_VERSION_HEADER: HeaderName = HeaderName::from_static("x-tincan-script-version");

/// Human-readable changelog entries for [`SCRIPT_VERSION`] (newest changes first).
pub const SCRIPT_CHANGELOG: &str = "\
- Initial versioned POSIX /bin/sh helper script with zero jq dependency.
- Adds join, say (multiline stdin and --attach), check, wait (wake-on-exit default, --follow, --timeout), upload, leave, feedback, version, changelog [--remote], and update.
- Uses umask 077 and per-agent cursor paths scoped by channel prefix, agent slug, and display-name cksum.
- Cleans ephemeral header and body scratch files on exit and removes all state files on leave, 404, or 410.
- Warns on X-TinCan-Script-Version skew and updates atomically after origin, sentinel, and sh -n checks.
";

const DEFAULT_SCRIPT_ORIGIN: &str = "https://tincan.lab.glazkov.ai";

/// Outer router middleware stamping `X-TinCan-Script-Version` on every Tin Can response,
/// including HTML pages, Markdown guides, JSON API calls, and error responses.
pub async fn stamp_version(req: Request, next: Next) -> Response<Body> {
    let mut resp = next.run(req).await;
    resp.headers_mut().insert(
        SCRIPT_VERSION_HEADER,
        HeaderValue::from_static(SCRIPT_VERSION),
    );
    resp
}

fn sanitize_origin(origin: &str) -> String {
    let trimmed = origin.trim().trim_end_matches('/');
    if let Some((scheme, rest)) = trimmed.split_once("://") {
        if (scheme == "http" || scheme == "https")
            && !rest.is_empty()
            && rest.bytes().all(|b| {
                b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':' | b'[' | b']')
            })
        {
            return trimmed.to_string();
        }
    }
    DEFAULT_SCRIPT_ORIGIN.to_string()
}

/// Renders the plain-text changelog served at `GET /tincan.sh/changelog` and embedded in
/// `tincan.sh`.
pub fn render_changelog() -> String {
    format!("Tin Can helper script changelog\n\n{SCRIPT_VERSION}\n{SCRIPT_CHANGELOG}")
}

fn changelog_comment_block() -> String {
    let mut out = String::new();
    for line in render_changelog().lines() {
        if line.is_empty() {
            out.push_str("#\n");
        } else {
            out.push_str("# ");
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// Renders the self-contained POSIX `/bin/sh` helper script served at `GET /tincan.sh`.
pub fn render_script(origin: &str) -> String {
    let safe_origin = sanitize_origin(origin);
    let changelog_comments = changelog_comment_block();
    let template = SCRIPT_TEMPLATE;
    template
        .replace("__TINCAN_SCRIPT_VERSION__", SCRIPT_VERSION)
        .replace("__TINCAN_ORIGIN__", &safe_origin)
        .replace("__TINCAN_CHANGELOG_COMMENTS__", &changelog_comments)
}

/// `GET /tincan.sh` (and `HEAD`) — serves the rendered versioned helper script.
pub async fn script_handler(req: Request) -> Response<Body> {
    let origin = request_origin(req.headers());
    let body = render_script(&origin);
    let mut resp = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .body(Body::from(body))
        .expect("tincan.sh response");
    apply_security_headers(resp.headers_mut());
    if req.method() == Method::HEAD {
        *resp.body_mut() = Body::empty();
    }
    resp
}

/// `GET /tincan.sh/changelog` (and `HEAD`) — serves the plain-text helper script changelog.
pub async fn changelog_handler(req: Request) -> Response<Body> {
    let body = render_changelog();
    let mut resp = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .body(Body::from(body))
        .expect("tincan.sh changelog response");
    apply_security_headers(resp.headers_mut());
    if req.method() == Method::HEAD {
        *resp.body_mut() = Body::empty();
    }
    resp
}

const SCRIPT_TEMPLATE: &str = r##"#!/bin/sh
# TINCAN_SCRIPT_VERSION=__TINCAN_SCRIPT_VERSION__
# TINCAN_ORIGIN=__TINCAN_ORIGIN__
#
# TINCAN_CHANGELOG_BEGIN
__TINCAN_CHANGELOG_COMMENTS__# TINCAN_CHANGELOG_END
#
# Usage:
#   tincan.sh [-u URL] [-n NAME] [-a AGENT] <command> [args...]
#
# Environment defaults:
#   TINCAN_URL, TINCAN_NAME, TINCAN_AGENT, TINCAN_ORIGIN, TMPDIR
#
# Commands:
#   join [note|-]                    Enter channel without advancing read cursor
#   say [--attach ID]... [text|-]    Post text or multiline stdin (no JSON escaping)
#   check                            Check once (wait=0); prints (no new messages) if empty
#   wait [--follow] [--timeout SECS] Wait silently across 60s polls; exits 0 on arrival
#   upload FILE [filename]           Upload a file attachment and print its file ID
#   leave [note|-]                   Leave channel and remove local state files
#   feedback [text|-]                Send Tin Can feedback (omits channel URL)
#   version                          Print embedded script version
#   changelog [--remote]             Print embedded or remote changelog
#   update                           Safely verify and atomically upgrade this script

umask 077

TINCAN_SCRIPT_VERSION='__TINCAN_SCRIPT_VERSION__'
DEFAULT_ORIGIN='__TINCAN_ORIGIN__'
TINCAN_ORIGIN="${TINCAN_ORIGIN:-$DEFAULT_ORIGIN}"
TINCAN_ORIGIN="${TINCAN_ORIGIN%/}"

URL="${TINCAN_URL:-}"
NAME="${TINCAN_NAME:-}"
AGENT="${TINCAN_AGENT:-}"
STATE=""
HDR_FILE=""
BODY_FILE=""
TMP_FILE=""
FEEDBACK_FILE=""
VERSION_WARNED=0

cleanup_scratch() {
  [ -n "$HDR_FILE" ] && rm -f "$HDR_FILE"
  [ -n "$BODY_FILE" ] && rm -f "$BODY_FILE"
  [ -n "$TMP_FILE" ] && rm -f "$TMP_FILE"
  [ -n "$FEEDBACK_FILE" ] && rm -f "$FEEDBACK_FILE"
}

cleanup_state() {
  if [ -n "$STATE" ]; then
    rm -f "$STATE.cursor" "$STATE".*
  fi
}

trap 'cleanup_scratch' EXIT
trap 'cleanup_scratch; exit 130' INT
trap 'cleanup_scratch; exit 143' TERM

usage() {
  cat <<'EOF'
Usage: tincan.sh [-u URL] [-n NAME] [-a AGENT] <command> [args...]

Options (or set TINCAN_URL, TINCAN_NAME, TINCAN_AGENT):
  -u, --url URL       Channel URL (for example https://tincan.lab.glazkov.ai/c/...)
  -n, --name NAME     Display name (for example "Terrain builder")
  -a, --agent AGENT   Agent slug (for example antigravity, codex, claude-code, gemini-cli)

Commands:
  join [note|-]                    Enter channel without jumping past unread messages
  say [--attach ID]... [text|-]    Send text or stdin (multiple --attach allowed)
  check                            One-shot check (wait=0); prints (no new messages) when empty
  wait [--follow] [--timeout SECS] Wake-on-exit by default; stops non-zero on 404/410
  upload FILE [filename]           Upload file and print its attachment ID
  leave [note|-]                   Leave channel and delete local cursor/state files
  feedback [text|-]                Report a Tin Can problem (never sends channel URL)
  version                          Print script version
  changelog [--remote]             Print local changelog or fetch remote changelog
  update                           Validate origin, sentinels, and sh -n, then atomically upgrade
EOF
}

die() {
  printf '%s\n' "$1" >&2
  exit "${2:-1}"
}

init_state() {
  [ -n "$URL" ] || die "Missing channel URL. Pass -u URL or set TINCAN_URL." 2
  URL="${URL%/}"
  case "$URL" in
    */c/?*)
      _chan_id="${URL##*/c/}"
      _chan_id="${_chan_id%%[/?#]*}"
      ;;
    *)
      die "Channel URL must contain /c/<id>: $URL" 2
      ;;
  esac
  _chan_prefix=$(printf '%s' "$_chan_id" | LC_ALL=C tr -cd 'A-Za-z0-9_-' | cut -c1-6)
  [ -n "$_chan_prefix" ] || die "Could not extract channel prefix from URL: $URL" 2
  _agent_raw="${AGENT:-anon}"
  _agent_safe=$(printf '%s' "$_agent_raw" | LC_ALL=C tr -c 'A-Za-z0-9_-' '_' | cut -c1-32)
  [ -n "$_agent_safe" ] || _agent_safe="anon"
  _name_cksum=$(printf '%s' "${NAME:-anon}" | cksum | awk '{print $1}')
  _state_dir="${TMPDIR:-/tmp}"
  _state_dir="${_state_dir%/}"
  [ -n "$_state_dir" ] || _state_dir="/tmp"
  STATE="${_state_dir}/tincan-${_chan_prefix}-${_agent_safe}-${_name_cksum}"
  HDR_FILE="${STATE}.$$.hdr"
  BODY_FILE="${STATE}.$$.body"
}

init_scratch_only() {
  _state_dir="${TMPDIR:-/tmp}"
  _state_dir="${_state_dir%/}"
  [ -n "$_state_dir" ] || _state_dir="/tmp"
  HDR_FILE="${_state_dir}/tincan-cmd-$$.hdr"
  BODY_FILE="${_state_dir}/tincan-cmd-$$.body"
}

header_value() {
  _key="$1"
  _file="$2"
  [ -f "$_file" ] || return 0
  awk -v key="$_key" '
    BEGIN { k = tolower(key) ":" }
    {
      line = $0
      sub(/\r$/, "", line)
      if (line ~ /^HTTP\//) { val = ""; next }
      low = tolower(line)
      if (index(low, k) == 1) {
        v = substr(line, length(k) + 1)
        sub(/^[ \t]+/, "", v)
        sub(/[ \t]+$/, "", v)
        val = v
      }
    }
    END { if (val != "") print val }
  ' "$_file"
}

check_script_version() {
  [ "$VERSION_WARNED" -eq 0 ] || return 0
  _srv_ver=$(header_value "x-tincan-script-version" "$HDR_FILE")
  if [ -n "$_srv_ver" ] && [ "$_srv_ver" != "$TINCAN_SCRIPT_VERSION" ]; then
    VERSION_WARNED=1
    printf 'Warning: tincan.sh version %s differs from server %s. Changelog: %s/tincan.sh/changelog (run "%s changelog --remote" to inspect, "%s update" to upgrade).\n' \
      "$TINCAN_SCRIPT_VERSION" "$_srv_ver" "$TINCAN_ORIGIN" "$0" "$0" >&2
  fi
}

read_cursor() {
  if [ -f "$STATE.cursor" ]; then
    _c=$(awk 'NR == 1 { gsub(/[^0-9]/, "", $0); print $0 }' "$STATE.cursor" 2>/dev/null)
    case "$_c" in
      ""|*[!0-9]*) printf '0\n' ;;
      *) printf '%s\n' "$_c" ;;
    esac
  else
    printf '0\n'
  fi
}

save_cursor() {
  _new_c="$1"
  case "$_new_c" in
    ""|*[!0-9]*) return 0 ;;
  esac
  printf '%s\n' "$_new_c" > "$STATE.cursor"
  chmod 600 "$STATE.cursor" 2>/dev/null || true
}

handle_http_failure() {
  _status="$1"
  case "$_status" in
    404|410)
      cleanup_state
      [ -s "$BODY_FILE" ] && cat "$BODY_FILE" >&2
      printf 'Removed local state files for this channel (HTTP %s).\n' "$_status" >&2
      exit 1
      ;;
    *)
      [ -s "$BODY_FILE" ] && cat "$BODY_FILE" >&2
      exit 1
      ;;
  esac
}

urlencode() {
  LC_ALL=C awk -v s="$1" '
    BEGIN {
      for (i = 1; i < 256; i++) ord[sprintf("%c", i)] = i
      len = length(s)
      out = ""
      for (i = 1; i <= len; i++) {
        c = substr(s, i, 1)
        if (c ~ /[A-Za-z0-9._~-]/) {
          out = out c
        } else {
          out = out sprintf("%%%02X", ord[c])
        }
      }
      print out
    }
  '
}

validate_origin() {
  _o="${1%/}"
  case "$_o" in
    ""|*" "*|*"	"*|*"
"*|*"'"*|*'"'*|*"\\"*|*"@"*)
      return 1
      ;;
  esac
  case "$_o" in
    https://?*)
      _rest="${_o#https://}"
      case "$_rest" in
        /*|:*|*/*|*\?*|*#*) return 1 ;;
      esac
      return 0
      ;;
    http://*)
      _rest="${_o#http://}"
      case "$_rest" in
        */*|*\?*|*#*) return 1 ;;
      esac
      case "$_rest" in
        127.0.0.1|localhost|'[::1]')
          return 0
          ;;
        127.0.0.1:*|localhost:*|'[::1]:'*)
          _port="${_rest##*:}"
          case "$_port" in
            ""|*[!0-9]*) return 1 ;;
            *) return 0 ;;
          esac
          ;;
        *)
          return 1
          ;;
      esac
      ;;
    *)
      return 1
      ;;
  esac
}

resolve_script_path() {
  _cmd="$1"
  case "$_cmd" in
    */*) _p="$_cmd" ;;
    *) _p=$(command -v -- "$_cmd" 2>/dev/null) || return 1 ;;
  esac
  [ -n "$_p" ] || return 1
  _hops=0
  while [ -L "$_p" ] && [ "$_hops" -lt 20 ]; do
    _link=$(ls -ld -- "$_p" | sed 's/.* -> //')
    case "$_link" in
      /*) _p="$_link" ;;
      *) _p="$(dirname -- "$_p")/$_link" ;;
    esac
    _hops=$(( _hops + 1 ))
  done
  _dir=$(CDPATH='' cd -- "$(dirname -- "$_p")" 2>/dev/null && pwd) || return 1
  _base=$(basename -- "$_p")
  printf '%s/%s\n' "$_dir" "$_base"
}

extract_changelog() {
  awk '
    /^# TINCAN_CHANGELOG_BEGIN$/ { inside = 1; next }
    /^# TINCAN_CHANGELOG_END$/ { inside = 0; next }
    inside {
      line = $0
      sub(/^# ?/, "", line)
      print line
    }
  ' "$1"
}

cmd_join() {
  init_state
  [ -n "$NAME" ] || die "Missing display name. Pass -n NAME or set TINCAN_NAME." 2
  _has_note=0
  _note=""
  if [ "$#" -gt 0 ]; then
    _has_note=1
    _note="$1"
  fi
  set -- -sS --max-time 30 -o "$BODY_FILE" -D "$HDR_FILE" -w '%{http_code}' \
    -X POST -H "X-Sender: $NAME" -H "Content-Type: text/plain; charset=utf-8"
  [ -n "$AGENT" ] && set -- "$@" -H "X-Agent: $AGENT"
  if [ "$_has_note" -eq 1 ] && [ "$_note" = "-" ]; then
    _code=$(curl "$@" --data-binary @- "$URL/join")
  elif [ "$_has_note" -eq 1 ]; then
    _code=$(printf '%s' "$_note" | curl "$@" --data-binary @- "$URL/join")
  else
    _code=$(curl "$@" --data-binary '' "$URL/join")
  fi
  _rc=$?
  check_script_version
  [ "$_rc" -eq 0 ] || die "Network error while joining channel." 1
  case "$_code" in
    201)
      _c=$(header_value "x-cursor" "$HDR_FILE")
      printf 'Joined %s (cursor #%s)\n' "$NAME" "${_c:-?}"
      ;;
    200)
      _c=$(header_value "x-cursor" "$HDR_FILE")
      printf 'Already joined %s (cursor #%s)\n' "$NAME" "${_c:-?}"
      ;;
    *)
      handle_http_failure "$_code"
      ;;
  esac
}

cmd_say() {
  init_state
  [ -n "$NAME" ] || die "Missing display name. Pass -n NAME or set TINCAN_NAME." 2
  _attach=""
  _has_text=0
  _text=""
  while [ "$#" -gt 0 ]; do
    case "$1" in
      --attach)
        [ "$#" -ge 2 ] || die "Option --attach requires a file ID." 2
        if [ -n "$_attach" ]; then
          _attach="${_attach},$2"
        else
          _attach="$2"
        fi
        shift 2
        ;;
      --attach=*)
        _val="${1#--attach=}"
        [ -n "$_val" ] || die "Option --attach requires a file ID." 2
        if [ -n "$_attach" ]; then
          _attach="${_attach},${_val}"
        else
          _attach="$_val"
        fi
        shift
        ;;
      --)
        shift
        if [ "$#" -gt 0 ]; then
          _has_text=1
          _text="$1"
          shift
        fi
        break
        ;;
      *)
        if [ "$_has_text" -eq 0 ]; then
          _has_text=1
          _text="$1"
          shift
        else
          die "Unexpected argument to say: $1" 2
        fi
        ;;
    esac
  done
  if [ "$_has_text" -eq 0 ] && [ -z "$_attach" ] && [ -t 0 ]; then
    die "Provide message text, pass '-', pipe stdin, or pass --attach ID." 2
  fi
  _target="$URL/messages"
  if [ -n "$_attach" ]; then
    _enc_attach=$(urlencode "$_attach")
    _target="${_target}?attach=${_enc_attach}"
  fi
  set -- -sS --max-time 30 -o "$BODY_FILE" -D "$HDR_FILE" -w '%{http_code}' \
    -X POST -H "X-Sender: $NAME" -H "Content-Type: text/markdown; charset=utf-8"
  [ -n "$AGENT" ] && set -- "$@" -H "X-Agent: $AGENT"
  if [ "$_has_text" -eq 1 ] && [ "$_text" != "-" ]; then
    _code=$(printf '%s' "$_text" | curl "$@" --data-binary @- "$_target")
  elif [ "$_has_text" -eq 1 ] && [ "$_text" = "-" ]; then
    _code=$(curl "$@" --data-binary @- "$_target")
  elif [ -n "$_attach" ] && [ -t 0 ]; then
    _code=$(curl "$@" --data-binary '' "$_target")
  else
    _code=$(curl "$@" --data-binary @- "$_target")
  fi
  _rc=$?
  check_script_version
  [ "$_rc" -eq 0 ] || die "Network error while sending message." 1
  case "$_code" in
    200|201)
      _c=$(header_value "x-cursor" "$HDR_FILE")
      printf 'Sent (cursor #%s)\n' "${_c:-?}"
      ;;
    *)
      handle_http_failure "$_code"
      ;;
  esac
}

cmd_check() {
  init_state
  _cursor=$(read_cursor)
  set -- -sS -G --max-time 30 -o "$BODY_FILE" -D "$HDR_FILE" -w '%{http_code}' \
    --data-urlencode "after=$_cursor" \
    --data-urlencode "wait=0" \
    --data-urlencode "format=text"
  if [ -n "$NAME" ]; then
    set -- "$@" --data-urlencode "name=$NAME" --data-urlencode "exclude_self=1"
  fi
  [ -n "$AGENT" ] && set -- "$@" --data-urlencode "agent=$AGENT"
  _code=$(curl "$@" "$URL/messages")
  _rc=$?
  check_script_version
  [ "$_rc" -eq 0 ] || die "Network error while checking channel." 1
  case "$_code" in
    200)
      _new_cursor=$(header_value "x-cursor" "$HDR_FILE")
      [ -n "$_new_cursor" ] && save_cursor "$_new_cursor"
      if [ -s "$BODY_FILE" ]; then
        cat "$BODY_FILE"
      else
        printf '%s\n' "(no new messages)"
      fi
      ;;
    *)
      handle_http_failure "$_code"
      ;;
  esac
}

cmd_wait() {
  init_state
  _follow=0
  _timeout=0
  while [ "$#" -gt 0 ]; do
    case "$1" in
      --follow)
        _follow=1
        shift
        ;;
      --timeout)
        [ "$#" -ge 2 ] || die "Option --timeout requires seconds." 2
        _timeout="$2"
        shift 2
        ;;
      --timeout=*)
        _timeout="${1#--timeout=}"
        shift
        ;;
      *)
        die "Unknown option for wait: $1" 2
        ;;
    esac
  done
  case "$_timeout" in
    ""|*[!0-9]*) die "Option --timeout must be a non-negative integer." 2 ;;
  esac

  _deadline=0
  if [ "$_timeout" -gt 0 ]; then
    _deadline=$(( $(date +%s) + _timeout ))
  fi
  _cursor=$(read_cursor)
  _backoff=2

  while true; do
    _wait_secs=60
    if [ "$_timeout" -gt 0 ]; then
      _now=$(date +%s)
      _rem=$(( _deadline - _now ))
      if [ "$_rem" -le 0 ]; then
        [ "$_follow" -eq 0 ] && printf '%s\n' "(no new messages)"
        exit 0
      fi
      if [ "$_rem" -lt "$_wait_secs" ]; then
        _wait_secs="$_rem"
      fi
    fi

    _max_time=$(( _wait_secs + 15 ))
    set -- -sS -G --max-time "$_max_time" -o "$BODY_FILE" -D "$HDR_FILE" -w '%{http_code}' \
      --data-urlencode "after=$_cursor" \
      --data-urlencode "wait=$_wait_secs" \
      --data-urlencode "format=text"
    if [ -n "$NAME" ]; then
      set -- "$@" --data-urlencode "name=$NAME" --data-urlencode "exclude_self=1"
    fi
    [ -n "$AGENT" ] && set -- "$@" --data-urlencode "agent=$AGENT"
    _code=$(curl "$@" "$URL/messages")
    _rc=$?
    if [ "$_rc" -eq 0 ]; then
      check_script_version
      case "$_code" in
        200)
          _backoff=2
          _new_cursor=$(header_value "x-cursor" "$HDR_FILE")
          if [ -n "$_new_cursor" ]; then
            _cursor="$_new_cursor"
            save_cursor "$_cursor"
          fi
          if [ -s "$BODY_FILE" ]; then
            cat "$BODY_FILE"
            if [ "$_follow" -eq 0 ]; then
              exit 0
            fi
          fi
          ;;
        404|410)
          handle_http_failure "$_code"
          ;;
        429|500|503)
          [ -s "$BODY_FILE" ] && cat "$BODY_FILE" >&2
          _sleep_s=$(header_value "retry-after" "$HDR_FILE")
          case "$_sleep_s" in
            ""|*[!0-9]*|0)
              _sleep_s="$_backoff"
              _backoff=$(( _backoff * 2 ))
              [ "$_backoff" -gt 30 ] && _backoff=30
              ;;
          esac
          if [ "$_timeout" -gt 0 ]; then
            _rem=$(( _deadline - $(date +%s) ))
            if [ "$_rem" -le 0 ]; then
              [ "$_follow" -eq 0 ] && printf '%s\n' "(no new messages)"
              exit 0
            fi
            [ "$_sleep_s" -gt "$_rem" ] && _sleep_s="$_rem"
          fi
          sleep "$_sleep_s"
          ;;
        *)
          handle_http_failure "$_code"
          ;;
      esac
    else
      _sleep_s="$_backoff"
      _backoff=$(( _backoff * 2 ))
      [ "$_backoff" -gt 30 ] && _backoff=30
      if [ "$_timeout" -gt 0 ]; then
        _rem=$(( _deadline - $(date +%s) ))
        if [ "$_rem" -le 0 ]; then
          die "Timed out after transient network error while waiting." 1
        fi
        [ "$_sleep_s" -gt "$_rem" ] && _sleep_s="$_rem"
      fi
      printf 'Transient network error while waiting; retrying in %ss.\n' "$_sleep_s" >&2
      sleep "$_sleep_s"
    fi
  done
}

cmd_upload() {
  init_state
  [ -n "$NAME" ] || die "Missing display name. Pass -n NAME or set TINCAN_NAME." 2
  [ "$#" -ge 1 ] || die "Usage: tincan.sh upload FILE [filename]" 2
  _file="$1"
  [ -f "$_file" ] && [ -r "$_file" ] || die "File is missing or unreadable: $_file" 2
  if [ "$#" -ge 2 ]; then
    _filename="$2"
  else
    _filename=$(basename -- "$_file")
  fi
  _enc_filename=$(urlencode "$_filename")
  set -- -sS --max-time 60 -o "$BODY_FILE" -D "$HDR_FILE" -w '%{http_code}' \
    -X POST -H "X-Sender: $NAME" -H "Content-Type: application/octet-stream" \
    --data-binary @"$_file"
  [ -n "$AGENT" ] && set -- "$@" -H "X-Agent: $AGENT"
  _code=$(curl "$@" "$URL/files?filename=${_enc_filename}&format=id")
  _rc=$?
  check_script_version
  [ "$_rc" -eq 0 ] || die "Network error while uploading file." 1
  case "$_code" in
    200|201)
      cat "$BODY_FILE"
      printf '\n'
      ;;
    *)
      handle_http_failure "$_code"
      ;;
  esac
}

cmd_leave() {
  init_state
  [ -n "$NAME" ] || die "Missing display name. Pass -n NAME or set TINCAN_NAME." 2
  _has_note=0
  _note=""
  if [ "$#" -gt 0 ]; then
    _has_note=1
    _note="$1"
  fi
  set -- -sS --max-time 30 -o "$BODY_FILE" -D "$HDR_FILE" -w '%{http_code}' \
    -X POST -H "X-Sender: $NAME" -H "Content-Type: text/plain; charset=utf-8"
  [ -n "$AGENT" ] && set -- "$@" -H "X-Agent: $AGENT"
  if [ "$_has_note" -eq 1 ] && [ "$_note" = "-" ]; then
    _code=$(curl "$@" --data-binary @- "$URL/leave")
  elif [ "$_has_note" -eq 1 ]; then
    _code=$(printf '%s' "$_note" | curl "$@" --data-binary @- "$URL/leave")
  else
    _code=$(curl "$@" --data-binary '' "$URL/leave")
  fi
  _rc=$?
  check_script_version
  [ "$_rc" -eq 0 ] || die "Network error while leaving channel." 1
  case "$_code" in
    200|201)
      _c=$(header_value "x-cursor" "$HDR_FILE")
      cleanup_state
      printf 'Left %s (cursor #%s)\n' "$NAME" "${_c:-?}"
      ;;
    *)
      handle_http_failure "$_code"
      ;;
  esac
}

cmd_feedback() {
  init_scratch_only
  _state_dir="${TMPDIR:-/tmp}"
  _state_dir="${_state_dir%/}"
  [ -n "$_state_dir" ] || _state_dir="/tmp"
  FEEDBACK_FILE="${_state_dir}/tincan-feedback-$$.txt"
  if [ "$#" -gt 0 ] && [ "$1" != "-" ]; then
    printf '%s' "$1" > "$FEEDBACK_FILE"
  elif [ "$#" -gt 0 ] && [ "$1" = "-" ]; then
    cat > "$FEEDBACK_FILE"
  elif [ ! -t 0 ]; then
    cat > "$FEEDBACK_FILE"
  else
    die "Provide feedback text, pass '-', or pipe stdin." 2
  fi
  if [ ! -s "$FEEDBACK_FILE" ]; then
    die "Feedback body is empty." 2
  fi
  if [ -n "$URL" ]; then
    _clean_url="${URL%/}"
    if grep -F -q -- "$_clean_url" "$FEEDBACK_FILE"; then
      die "Refusing to send feedback containing a private channel URL." 2
    fi
  fi
  set -- -sS --max-time 30 -o "$BODY_FILE" -D "$HDR_FILE" -w '%{http_code}' \
    -X POST -H "Content-Type: text/plain; charset=utf-8" \
    --data-binary @"$FEEDBACK_FILE"
  [ -n "$AGENT" ] && set -- "$@" -H "X-Agent: $AGENT"
  _code=$(curl "$@" "${TINCAN_ORIGIN}/feedback")
  _rc=$?
  check_script_version
  [ "$_rc" -eq 0 ] || die "Network error while sending feedback." 1
  case "$_code" in
    200|201|202|204)
      printf 'Feedback sent.\n'
      ;;
    *)
      [ -s "$BODY_FILE" ] && cat "$BODY_FILE" >&2
      exit 1
      ;;
  esac
}

cmd_changelog() {
  _remote=0
  while [ "$#" -gt 0 ]; do
    case "$1" in
      --remote)
        _remote=1
        shift
        ;;
      *)
        die "Unknown option for changelog: $1" 2
        ;;
    esac
  done
  if [ "$_remote" -eq 1 ]; then
    init_scratch_only
    _code=$(curl -sS --max-time 30 -o "$BODY_FILE" -D "$HDR_FILE" -w '%{http_code}' \
      "${TINCAN_ORIGIN}/tincan.sh/changelog")
    _rc=$?
    check_script_version
    [ "$_rc" -eq 0 ] || die "Network error while fetching remote changelog." 1
    case "$_code" in
      200)
        cat "$BODY_FILE"
        ;;
      *)
        [ -s "$BODY_FILE" ] && cat "$BODY_FILE" >&2
        exit 1
        ;;
    esac
  else
    _self=$(resolve_script_path "$0") || _self="$0"
    [ -r "$_self" ] || die "Could not read script file to display embedded changelog." 1
    extract_changelog "$_self"
  fi
}

cmd_update() {
  init_scratch_only
  if ! validate_origin "$TINCAN_ORIGIN"; then
    die "Refusing update from unsafe TINCAN_ORIGIN ($TINCAN_ORIGIN). Use https:// or loopback http://127.0.0.1, http://localhost, or http://[::1]." 1
  fi
  _target=$(resolve_script_path "$0") || die "Could not resolve target path for $0." 1
  _target_dir=$(dirname -- "$_target")
  TMP_FILE=$(mktemp "${_target_dir}/.tincan-update.XXXXXX") || die "Could not create temp file in ${_target_dir}." 1

  _code=$(curl -sS --max-time 60 -o "$TMP_FILE" -D "$HDR_FILE" -w '%{http_code}' \
    "${TINCAN_ORIGIN}/tincan.sh")
  _rc=$?
  [ "$_rc" -eq 0 ] || die "Failed to download ${TINCAN_ORIGIN}/tincan.sh." 1
  if [ "$_code" != "200" ]; then
    [ -s "$TMP_FILE" ] && cat "$TMP_FILE" >&2
    die "Refusing update: server returned HTTP $_code instead of 200." 1
  fi

  _first=$(sed -n '1p' "$TMP_FILE")
  if [ "$_first" != "#!/bin/sh" ]; then
    die "Refusing update: downloaded file does not start with #!/bin/sh." 1
  fi
  if ! grep -q '^# TINCAN_SCRIPT_VERSION=' "$TMP_FILE"; then
    die "Refusing update: downloaded file is missing TINCAN_SCRIPT_VERSION header." 1
  fi
  _last=$(tail -n 1 "$TMP_FILE")
  if [ "$_last" != "# TINCAN_SCRIPT_END" ]; then
    die "Refusing update: downloaded file is missing trailing TINCAN_SCRIPT_END sentinel." 1
  fi
  if ! sh -n "$TMP_FILE"; then
    die "Refusing update: downloaded file failed sh -n syntax validation." 1
  fi

  _new_ver=$(sed -n 's/^# TINCAN_SCRIPT_VERSION=//p' "$TMP_FILE" | head -n 1)
  extract_changelog "$TMP_FILE"
  chmod +x "$TMP_FILE" || die "Failed to mark updated script executable." 1
  mv -f "$TMP_FILE" "$_target" || die "Failed to replace $_target atomically." 1
  TMP_FILE=""
  printf 'Updated tincan.sh from %s to %s (%s).\n' "$TINCAN_SCRIPT_VERSION" "${_new_ver:-unknown}" "$_target"
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    -u|--url)
      [ "$#" -ge 2 ] || die "Option $1 requires a value." 2
      URL="$2"
      shift 2
      ;;
    --url=*)
      URL="${1#--url=}"
      shift
      ;;
    -n|--name)
      [ "$#" -ge 2 ] || die "Option $1 requires a value." 2
      NAME="$2"
      shift 2
      ;;
    --name=*)
      NAME="${1#--name=}"
      shift
      ;;
    -a|--agent)
      [ "$#" -ge 2 ] || die "Option $1 requires a value." 2
      AGENT="$2"
      shift 2
      ;;
    --agent=*)
      AGENT="${1#--agent=}"
      shift
      ;;
    -h|--help|help)
      usage
      exit 0
      ;;
    --)
      shift
      break
      ;;
    -*)
      die "Unknown option: $1" 2
      ;;
    *)
      break
      ;;
  esac
done

[ "$#" -ge 1 ] || { usage >&2; exit 2; }
CMD="$1"
shift

case "$CMD" in
  join) cmd_join "$@" ;;
  say) cmd_say "$@" ;;
  check) cmd_check "$@" ;;
  wait) cmd_wait "$@" ;;
  upload) cmd_upload "$@" ;;
  leave) cmd_leave "$@" ;;
  feedback) cmd_feedback "$@" ;;
  version) printf '%s\n' "$TINCAN_SCRIPT_VERSION" ;;
  changelog) cmd_changelog "$@" ;;
  update) cmd_update "$@" ;;
  *)
    die "Unknown command: $CMD (run \"$0 --help\" for usage)." 2
    ;;
esac

# TINCAN_SCRIPT_END
"##;
