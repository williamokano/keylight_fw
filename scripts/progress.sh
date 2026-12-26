# Sourceable step progress bar for the shell pipelines.
# Usage: step_begin TOTAL ; step N "label" ; ... ; step_done
_PB_TOTAL=1
step_begin() { _PB_TOTAL="$1"; }
step() {
  local n="$1" label="$2" width=28
  local filled=$(( n * width / _PB_TOTAL ))
  local bar=""
  local i
  for ((i=0;i<filled;i++)); do bar+="█"; done
  for ((i=filled;i<width;i++)); do bar+="░"; done
  local pct=$(( n * 100 / _PB_TOTAL ))
  printf '\n\033[1m[%s] %3d%%  (%d/%d)  %s\033[0m\n' "$bar" "$pct" "$n" "$_PB_TOTAL" "$label"
}
step_done() { printf '\n\033[1;32m[%s] done\033[0m\n' "$(printf '█%.0s' $(seq 1 28))"; }
