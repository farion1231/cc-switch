#!/bin/sh
# Installed by CC Switch. Runs after each Grok Build Desktop turn and appends its
# token counts to a local file that CC Switch imports into its usage statistics.
# Only the fields listed below are kept: no email, no paths, no message text.
# Turn it off in CC Switch: Usage -> settings.
#
# It must never disturb the app: always print {} and exit 0.

umask 077
out="${0%/*}/grok-desktop-usage.jsonl"

line=$(awk -v at="$(date +%s)" '
  function pick(key, pattern) {
    if (!match(all, "\"" key "\"[ \t]*:[ \t]*" pattern)) return 0
    kept = kept substr(all, RSTART, RLENGTH) ","
    return 1
  }
  { all = all $0 " " }
  END {
    number = "[0-9]+"
    text = "\"[^\"\\\\]*\""
    if (!pick("input_tokens", number) || !pick("output_tokens", number)) exit
    if (!pick("conversation_id", text) || !pick("generation_id", text)) exit
    pick("cache_read_tokens", number)
    pick("cache_write_tokens", number)
    pick("loop_count", number)
    pick("model", text)
    pick("status", text)
    if (match(all, "\"(reasoning_)?effort\"[ \t]*,[ \t]*\"value\"[ \t]*:[ \t]*" text)) {
      effort = substr(all, RSTART, RLENGTH)
      sub(/^.*:[ \t]*/, "", effort)
      kept = kept "\"reasoning_effort\":" effort ","
    }
    printf "{%s\"at\":%s}", kept, at
  }
' 2>/dev/null)

if [ -n "$line" ]; then
  # CC Switch empties the file when it imports. Stop at 5 MB in case it is gone.
  size=$(wc -c <"$out" 2>/dev/null) || size=0
  if [ "${size:-0}" -lt 5242880 ]; then
    printf '%s\n' "$line" >>"$out"
  fi
fi 2>/dev/null

echo '{}'
exit 0
