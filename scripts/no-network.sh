#!/bin/sh
# No-network source guard (BRA-220). fatfish is local-only: what it captures
# never leaves the machine over the network. deny.toml bans the network
# crates; this guard covers what crate bans cannot see, in the Rust sources
# (everything rg finds as Rust, minus target/ and vendor/):
#   - std::net / tokio::net / TcpStream / TcpListener / UdpSocket /
#     ToSocketAddrs / libc::{socket,connect,sendto,getaddrinfo} / AF_INET(6),
#     anywhere;
#   - any string literal whose first word is curl, wget, nc, ssh or scp (bare
#     name or a path ending in it): Command::new("curl"), let t = "curl",
#     "sh" "-c" "curl ..." would bypass the crate bans by shelling out.
#   - include!/include_str!/include_bytes! and #[path] (BRA-223, BRA-225):
#     they pull in files the Rust scan does not see as written. Each must be
#     a "path" literal, relative to the file using it, that stays inside the
#     repo and names an existing file. include! and #[path] load code: a
#     "*.rs" file only, scanned too if under target/ or vendor/.
#     include_str!/include_bytes! files must not contain a socket API
#     ($net: TcpStream, std::net, ...) or the word curl, wget, nc, ssh or
#     scp (BRA-234: a #![doc = include_str!("../README.md")] doctest would
#     otherwise open a socket while the guard still passed). include_str or
#     include_bytes anywhere not
#     followed by "!" fails (use std::include_str as inc;, a re-export, a
#     token passed to another macro: m!(0, include_str)): inc!(..) or $n!(..)
#     would not be seen. So does a use or re-export of include. Those two
#     skip a comment-only line (BRA-227): a plain // first, blanks aside,
#     and no " or */ after it, so no string or /* */ it may sit in ends
#     there. /// and //! (doc comments, not ////) are not skipped: a
#     doctest in them compiles and runs.
# Two exceptions:
#   - src/owner_ui/http.rs may use std::net::TcpListener (the owner UI spike
#     server), every bind there must be called directly as bind( (no fn
#     pointer, turbofish or space), and every bind( must be exactly
#     bind(("127.0.0.1", PORT)) or bind("127.0.0.1:PORT"). Nothing else there.
#   - src/journal/embed_ipc.rs and src/onboard/ipc.rs may use local-only Unix
#     domain sockets (std::os::unix::net / UnixListener / UnixStream) for the
#     keyless embedding worker and the 0600 onboard turn bridge; all IP/DNS/libc
#     socket APIs ($net) remain hard-banned there too, and Unix sockets under
#     src/ are banned outside those two files.
#
# rg runs with --no-ignore --hidden --no-config: no .ignore / .rgignore /
# .gitignore / rg config can hide a file.
#
# The match is lexical, so a comment naming one of these also fails: reword
# it (bar the comment-only lines above; a /* */ comment or a // after code
# still counts). To allow a new socket use, open a ticket and get a ruling
# first.
# Accepted (#164 review): in an include_str!/include_bytes! file a tool name
# or socket API split up ("cu" "rl", "Tcp" "Stream" joined later) or not
# stored as plain ASCII/UTF-8 (UTF-16, escaped, compressed) passes. The
# scan is for words, not intent. A data file that names TcpStream in prose
# fails under the whole-file $net scan (BRA-234): reword it.
# Accepted (#165 review, BRA-226): rg does not follow symlinks, so a .rs
# file or directory linked in from outside the tree (mod netlink; with
# src/netlink.rs -> elsewhere) is not scanned. A bare include (no _str or
# _bytes) is checked in a use only, so a field or argument named include
# (Opt { include: true }, h(1, include)) passes, and so does include passed
# as a token to another macro (m!(0, include)): the two read the same.
# Every source rg uses --text (BRA-230): a NUL byte would otherwise make rg
# skip the whole .rs file as binary (use std::net::TcpStream; // <NUL>
# would pass). A .rs file that contains a NUL also fails outright.
# path = ".." after !( / !{ / ![ (macro args) is checked as #[path] too
# (BRA-230): m!(path = "net.txt") no longer slips through. #[$ident = ..]
# (dynamic attribute key) fails closed, whatever the value, even a "*.rs"
# file in the repo: m!(path) with #[$k = "net.txt"] or #[$k = "net.rs"].
# Accepted (BRA-232; do not chase with regex): a macro that leaves no
# path = literal where the guard looks passes. test-supply-chain.sh
# asserts that each of these passes today:
#   - #[$k $e "x"] called as m!(path =) (the literal is in the macro body);
#   - #[cfg_attr(all(), $k = "x")] called as m!(path) (dynamic key after
#     the comma);
#   - #[$a] called with path = "x" after a token other than !( / !{ / ![
#     or a comma: m!((path = "x")), m!(0; path = "x"), m!(x path = "x"),
#     m!(0 => path = "x");
#   - m!(0, include) with $n!("x") in the macro body (a bare include
#     outside a use, above).
#
# Offline; needs sh, rg, mktemp and rm. Run first by scripts/check.sh and by
# scripts/supply-chain.sh.
# Usage: sh scripts/no-network.sh [repo-root]   (default: this repo)
# Exit: 0 clean, 1 on any hit, 2 if rg is missing or fails.
set -eu
if [ $# -gt 0 ]; then
  cd "$1"
else
  cd "$(dirname "$0")/.."
fi
if ! command -v rg >/dev/null 2>&1; then
  echo "no-network: ripgrep (rg) is required: brew install ripgrep / apt install ripgrep" >&2
  exit 2
fi

allow=src/owner_ui/http.rs
allow_unix=src/journal/embed_ipc.rs
allow_unix_onboard=src/onboard/ipc.rs
fails=0
net='\b(std::net|tokio::net|TcpStream|TcpListener|UdpSocket|ToSocketAddrs|libc::(socket|connect|sendto|getaddrinfo)|AF_INET6?)\b'
unix_net='\b(std::os::unix::net|UnixStream|UnixListener|UnixDatagram)\b'
# A string literal whose first word is a network tool (optionally a path
# ending in it): "curl", "/usr/bin/curl -s ..", r#"wget"#. "ncat-not-nc" is
# fine. Lexical: a closing quote followed by one of these names also hits.
tool='"\s*(?:[^"\s]*/)?(?:curl|wget|nc|ssh|scp)(?:\.exe)?(?:[\s"\\]|$)'

# walk NAME RG-ARGS...: start rg over the Rust sources in the background,
# output in $tmp/NAME, exit status in $tmp/NAME.status. The three walks and
# the $allow checks run at the same time (BRA-225: guard wall time).
tmp="$(mktemp -d)" || exit 2
trap 'wait; rm -rf "$tmp"' EXIT
walk() {
  name="$1"
  shift
  (
    status=0
    rg --no-config --text --no-ignore --hidden --no-heading --line-number \
      --color never --type rust --glob '!/target/' --glob '!/vendor/' "$@" \
      >"$tmp/$name" || status=$?
    echo "$status" >"$tmp/$name.status"
  ) &
}
walk socket --glob "!/$allow" -e "$net" .
walk unix_socket --glob '/src/**' --glob "!/$allow_unix" --glob "!/$allow_unix_onboard" -e "$unix_net" .
walk tool -e "$tool" .
# include!/include_str!/include_bytes! and #[path] pull in files the other
# scans do not see as written (BRA-223, BRA-225). One multi-line walk lists
# each as one "FILE:LINE:KIND ARG" line (with --replace rg misnumbers a hit
# that follows a multi-line one; see flag):
#   - include!/include_str!/include_bytes! calls (KIND: the macro name; ARG:
#     ( "path" ) with any blanks or line breaks around the literal dropped,
#     as rustfmt wraps it; any other form, the rest of the line holding "!");
#   - path (raw or not) then "=" right after "#[" or "#![" (#[path = ..]),
#     with blanks or comments in between (KIND: path; ARG: the "path"
#     literal if one follows on that line, then the rest up to a ",", "]"
#     or line end): any value but a checked literal fails;
#   - path (raw or not) then "=" after any comma (#[cfg_attr(.., path =
#     ..)]), then a string literal (raw or not) or a macro variable ($p),
#     with blanks or comments in between (KIND: path; ARG: from the literal
#     or $ up to a ",", "]" or line end). rustc takes a literal only (a
#     macro call or any other value in #[path] is a hard error), so
#     format!("{path}", path = p) passes, but path = "x" (not "*.rs") or
#     path = $p fails (BRA-227).
#     No string or comment is parsed: #[cfg_attr(all(), doc = "]", path =
#     "net.txt")], doc = r"\", or /* " */ before path cannot hide it
#     (BRA-226).
#   - path = after !( / !{ / ![ (a macro argument list; KIND: path), same
#     string / raw / $ value rule (BRA-230): m!(path = "net.txt") fails;
#   - #[$ident = ..] (dynamic attribute key; no KIND, so always an
#     unexpected hit): m!(path) with #[$k = "net.txt"] in the macro body
#     fails (BRA-230), and so does #[$k = "net.rs"]: it fails closed.
# A use (up to its ";") of include, raw (r#) or not, right after use, ::,
# { or a comma and followed by as, a comma, ";" or "}", with blanks or
# comments in between (use core::include as inc; or a re-export), has a
# walk of its own (use): inc!(..) is not spelled include!, so the name never
# gets past use. A field or argument named include is fine. So do
# include_str and include_bytes not followed by "!" (blanks aside) (bare).
# Any hit of those two fails, bar a comment-only line (see commentonly).
inc1='\b(?P<im>include(?:_str|_bytes)?)\s*!(?:\s*(?P<id>[(\[{])\s*(?P<il>"[^"\\\n]*")\s*(?P<ie>[)\]}])|(?P<ix>[^\n]*))'
# c: blanks and comments (/* */ not nested, // to the line end).
c='(?:\s|/\*(?s:.*?)\*/|//[^\n]*)*'
inc2='#\s*!?\s*\['"$c"'(?:r#)?(?P<pk>path)'"$c"'=(?P<pa>[^\S\n]*(?:"[^"\n]*")?[^\]\n,]*)'
inc3=','"$c"'(?:r#)?(?P<pc>path)'"$c"'='"$c"'(?P<pv>(?:"[^"\n]*"|r#*"|\$)[^\]\n,]*)'
inc4='!\s*[(\[{]'"$c"'(?:r#)?(?P<pm>path)'"$c"'='"$c"'(?P<pn>(?:"[^"\n]*"|r#*"|\$)[^\]\n,)}]*)'
inc5='#\s*!?\s*\['"$c"'\$[A-Za-z_][A-Za-z0-9_]*'"$c"'=(?P<pz>[^\S\n]*(?:"[^"\n]*")?[^\]\n,]*)'
walk include --only-matching --multiline \
  --replace '${im}${pk}${pc}${pm} ${id}${il}${ie}${ix}${pa}${pv}${pn}${pz}' \
  -e "$inc1" -e "$inc2" -e "$inc3" -e "$inc4" -e "$inc5" .
# --null (NUL after FILE) so commentonly can read each line safely.
walk use --null --multiline \
  -e '\buse\b(?:[^;]*?(?:::|[{,]))?'"$c"'(?:r#)?include\b'"$c"'(?:as\b|[,;}])' .
# include_str/include_bytes as a bare name: renamed by a use (comments
# around as included), re-exported, or passed as a token to a macro that
# calls it. Only NAME! is a call (BRA-226).
walk bare --null --multiline -e '\binclude_(?:str|bytes)\b\s*(?:[^!\s]|\z)' .
# NUL in a .rs file (BRA-230): fail even if no other pattern hits. --text on
# the walks above already reads past NUL; this names the file clearly.
walk nul -a -l -e '\x00' .

# walked NAME WHAT: rg exit status of walk NAME (after wait); 2 if unknown.
walked() {
  status=2
  if [ -f "$tmp/$1.status" ]; then
    read -r status <"$tmp/$1.status" || status=2
  fi
  case "$status" in
    0 | 1) ;;
    *)
      echo "no-network: rg failed (exit $status) on: $2" >&2
      exit 2
      ;;
  esac
}

# scan NAME WHAT: any match of walk NAME is a failure.
scan() {
  walked "$1" "$2"
  if [ "$status" -eq 0 ]; then
    echo "no-network: FAIL $2" >&2
    while IFS= read -r line; do echo "  $line" >&2; done <"$tmp/$1"
    fails=$((fails + 1))
  fi
}

# commentonly NAME WHAT: scan, but drop each line of a hit of --null walk
# NAME that is comment-only: a plain "//" first (blanks aside), then no '"'
# and no "*/". Such a line holds no code: it is a // comment, or a string or
# /* */ comment that does not end on that line (BRA-227). A doc comment
# (/// or //!, not ////) is not skipped: its ``` blocks are doctests that
# compile and run. A hit fails if any of its lines is left (rg prints every
# line of a multi-line hit).
commentonly() {
  walked "$1" "$2"
  [ "$status" -eq 0 ] || return 0
  status=0
  rg --no-config --text --no-filename --no-line-number --color never \
    --invert-match -e '^[^\x00]*\x00[0-9]+:[[:blank:]]*//(?://|[^/!"*]|\*+[^"*/]|\**$)(?:[^"*]|\*+[^"*/])*\**$' \
    -- "$tmp/$1" >"$tmp/$1.code" || status=$?
  case "$status" in
    0)
      echo "no-network: FAIL $2" >&2
      rg --no-config --text --no-filename --no-line-number --color never \
        --replace : -e '\x00' -- "$tmp/$1.code" >"$tmp/$1.show" || :
      while IFS= read -r line; do echo "  $line" >&2; done <"$tmp/$1.show"
      fails=$((fails + 1))
      ;;
    1) ;;
    *)
      echo "no-network: rg failed (exit $status) on: $2" >&2
      exit 2
      ;;
  esac
}

# allowed WHAT OK-RE RG-ARGS...: rg -o RG-ARGS over $allow; each match
# (LINE:TEXT) must match OK-RE, else a failure. rg exit 1 is "no match".
allowed() {
  what="$1"
  ok="$2"
  shift 2
  status=0
  out="$(rg --no-config --text --line-number --only-matching --color never "$@" \
    "$allow")" || status=$?
  case "$status" in
    0) ;;
    1) return 0 ;;
    *)
      echo "no-network: rg failed (exit $status) on: $what" >&2
      exit 2
      ;;
  esac
  status=0
  out="$(printf '%s\n' "$out" | rg --no-config -v -e "$ok")" || status=$?
  case "$status" in
    0)
      echo "no-network: FAIL $what" >&2
      printf '%s\n' "$out" | while IFS= read -r line; do echo "  $allow:$line" >&2; done
      fails=$((fails + 1))
      ;;
    1) ;;
    *)
      echo "no-network: rg failed (exit $status) on: $what" >&2
      exit 2
      ;;
  esac
}

if [ -f "$allow" ]; then
  # In the allowlisted file: TcpListener only. List every socket token
  # (std::net::TcpListener as one token), then drop the TcpListener ones;
  # whatever is left (UdpSocket, std::net::IpAddr, std::net::*, ...) fails.
  allowed "socket API other than TcpListener in $allow" \
    '^[0-9]+:(std::net::)?TcpListener$' -e "\bstd::net::TcpListener\b|$net"
  # Loopback only: each bind( up to its first ")" and the ")"s after it must
  # be exactly bind(("127.0.0.1", PORT)) or bind("127.0.0.1:DIGITS"), PORT
  # a name or digits. ("0.0.0.0", 0), a variable, "127.0.0.1:0".replace(..),
  # ("127.0.0.1", f(x)), ... fail (BRA-225: only the start was checked).
  allowed "bind to other than 127.0.0.1 in $allow" \
    '^[0-9]+:bind\((\("127\.0\.0\.1", *([A-Za-z_][A-Za-z0-9_]*|[0-9]+)\)|"127\.0\.0\.1:[0-9]+")\)$' \
    -e '\bbind\([^)]*\)*'
  # So every bind must be a direct bind( call, or the check above misses it:
  # let b = TcpListener::bind; b(("0.0.0.0", p)), bind::<..>(..), bind (..).
  allowed "bind not called directly in $allow" '^[0-9]+:bind\($' -e '\bbind\b.?'
fi

wait
scan socket "socket API outside $allow"
scan unix_socket "Unix socket API in src/ outside $allow_unix and $allow_unix_onboard"
scan tool "network tool in a string literal"
commentonly bare "include_str/include_bytes not called as NAME!(..) (renamed, re-exported or passed on)"
commentonly use "include macro renamed or re-exported in a use"
scan nul "NUL byte in a .rs file (rg would skip it as binary without --text)"
walked include include
# Each include!/#[path] must be a "path" literal relative to the file using
# it (no \), stay inside the repo once "." and ".." are folded, and name an
# existing file: a file generated at build time cannot be scanned.
# include! and #[path] load code: "*.rs" only. Under target/ or vendor/ (not
# scanned above) that file is scanned below. include_str!/include_bytes!
# files are scanned below for a socket API ($net) or a network tool's name
# as a word (BRA-234): their text is a string literal too, and a doc-include
# runs any rust fences as doctests. Pure sh per hit, then one rg per list
# (BRA-225: one rg per include made the guard 5x slower).
bad=""
data=""
code=""
# flag FILE K TEXT: add "FILE:LINE:TEXT" to $bad for the K-th include walk
# hit in FILE. Failures only: the same walk on FILE without --replace prints
# every line of a hit, each with the right line number and the hit's offset.
flag() {
  k=0
  prev=""
  line="?"
  rg --no-config --text --line-number --byte-offset --only-matching --multiline \
    --color never -e "$inc1" -e "$inc2" -e "$inc3" -e "$inc4" -e "$inc5" -- "$1" >"$tmp/lineof" || :
  while IFS=: read -r n o _; do
    [ "$o" != "$prev" ] || continue
    prev="$o"
    k=$((k + 1))
    if [ "$k" -eq "$2" ]; then
      line="$n"
      break
    fi
  done <"$tmp/lineof"
  bad="$bad  $1:$line:$3
"
}
set --
file=""
while IFS= read -r hit; do
  [ -n "$hit" ] || continue
  if [ "${hit%%:*}" = "$file" ]; then
    nth=$((nth + 1))
  else
    file="${hit%%:*}"
    nth=1
  fi
  rest="${hit#*:*:}"
  kind="${rest%% *}"
  arg="${rest#* }"
  why=""
  case "$kind" in
    include | include_str | include_bytes) text="$kind!$arg" ;;
    path) text="path = ${arg#"${arg%%[![:space:]]*}"}" ;;
    *)
      text="$kind $arg"
      why="unexpected include walk hit"
      ;;
  esac
  # The literal: after blanks, "path" for #[path]; ( [ or {, "path", then
  # only ) ] or } for a macro (the walk dropped the blanks in between).
  lit=""
  a="${arg#"${arg%%[![:space:]]*}"}"
  if [ "$kind" != path ]; then
    case "$a" in
      [\(\[{]*) a="${a#?}" ;;
      *) a="" ;;
    esac
  fi
  case "$a" in
    \"*\"*)
      lit="${a#\"}"
      tail="${lit#*\"}"
      lit="${lit%%\"*}"
      if [ "$kind" != path ]; then
        case "$tail" in [\)\]}]) ;; *) lit="" ;; esac
      fi
      ;;
  esac
  # Fold "." and ".." in DIR/lit into $t; climbing above the repo root fails.
  # (Inside an inline mod m { } block rustc resolves #[path] from DIR/m: that
  # file is a .rs in the scan unless it lands in target/ or vendor/.)
  t=""
  case "$lit" in
    "" | /* | *\\*) [ -n "$why" ] || why="not a relative \"path\" literal" ;;
    *)
      rest="${file%/*}/$lit/"
      while [ -n "$rest" ]; do
        seg="${rest%%/*}"
        rest="${rest#*/}"
        case "$seg" in
          "" | .) ;;
          ..)
            if [ -z "$t" ]; then
              [ -n "$why" ] || why="outside the repo"
              break
            fi
            case "$t" in */*) t="${t%/*}" ;; *) t="" ;; esac
            ;;
          *) t="${t:+$t/}$seg" ;;
        esac
      done
      ;;
  esac
  if [ -z "$why" ]; then
    case "$kind:$t" in
      include_*) ;;
      *:*?.rs) ;;
      *) why="loads a non-.rs file as code" ;;
    esac
  fi
  if [ -z "$why" ] && [ ! -f "$t" ]; then
    why="no such file: $t"
  fi
  if [ -z "$why" ]; then
    case "$kind:$t" in
      include_*)
        set -- "$@" "$t"
        data="$data$t	$file	$nth	$text
"
        ;;
      *:[Tt][Aa][Rr][Gg][Ee][Tt]/* | *:[Vv][Ee][Nn][Dd][Oo][Rr]/*)
        code="$code$t
"
        ;;
    esac
  fi
  if [ -n "$why" ]; then
    flag "$file" "$nth" "$text ($why)"
  fi
done <"$tmp/include"
# One rg over every include_str!/include_bytes! file: socket APIs and tool
# names (BRA-234 whole-file scan; no fence parsing).
if [ $# -gt 0 ]; then
  status=0
  named="$(rg --no-config --text --files-with-matches \
    -e "$net" -e '\b(curl|wget|nc|ssh|scp)\b' -- "$@")" || status=$?
  case "$status" in
    0)
      while IFS='	' read -r t file nth text; do
        case "
$named
" in
          *"
$t
"*) flag "$file" "$nth" "$text ($t has a network API or tool name)" ;;
        esac
      done <<EOF
$data
EOF
      ;;
    1) ;;
    *)
      echo "no-network: rg failed (exit $status) on: include_str!/include_bytes! files" >&2
      exit 2
      ;;
  esac
fi
# One rg over every included .rs under target/ or vendor/: no socket API or
# tool literal, and (not resolved again) no include*/#[path] of its own.
if [ -n "$code" ]; then
  set --
  while IFS= read -r t; do
    [ -z "$t" ] || set -- "$@" "$t"
  done <<EOF
$code
EOF
  status=0
  out="$(rg --no-config --text --no-heading --with-filename --line-number \
    --color never -e "$net" \
    -e "$tool" -e '\binclude(_str|_bytes)?\b' -e '\bpath\s*=' -- "$@")" ||
    status=$?
  case "$status" in
    0)
      bad="$bad$(printf '%s\n' "$out" | while IFS= read -r line; do
        echo "  $line (included from outside the scan)"
      done)
"
      ;;
    1) ;;
    *)
      echo "no-network: rg failed (exit $status) on: included target/ vendor/ files" >&2
      exit 2
      ;;
  esac
fi
if [ -n "$bad" ]; then
  echo "no-network: FAIL include!/include_str!/include_bytes!/#[path] not a checked in-tree literal, or pulling in network code or a network tool name" >&2
  printf '%s' "$bad" >&2
  fails=$((fails + 1))
fi

if [ "$fails" -ne 0 ]; then
  echo "no-network: $fails check(s) failed (BRA-220: fatfish never uses the network)." >&2
  exit 1
fi
echo "no-network: ok"
