# Installed by CC Switch. Runs after each Grok Build Desktop turn and appends its
# token counts to a local file that CC Switch imports into its usage statistics.
# Only the fields listed below are kept: no email, no paths, no message text.
# Turn it off in CC Switch: Usage -> settings.
#
# It must never disturb the app: always print {} and exit 0.
# Keep this file ASCII: Windows PowerShell 5.1 reads it in the system code page.

$ErrorActionPreference = 'Stop'
try {
  $turn = [Console]::In.ReadToEnd().TrimStart([char]0xFEFF) | ConvertFrom-Json
  if ($null -ne $turn.input_tokens -and $null -ne $turn.output_tokens) {
    $row = [ordered]@{}
    $keys = 'input_tokens', 'output_tokens', 'conversation_id', 'generation_id',
      'cache_read_tokens', 'cache_write_tokens', 'loop_count', 'model', 'status'
    foreach ($key in $keys) {
      if ($null -ne $turn.$key) { $row[$key] = $turn.$key }
    }
    foreach ($param in @($turn.model_params)) {
      if ($param.id -eq 'reasoning_effort' -or $param.id -eq 'effort') {
        $row['reasoning_effort'] = $param.value
      }
    }
    $row['at'] = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
    $line = ($row | ConvertTo-Json -Compress) + "`n"

    $out = Join-Path $PSScriptRoot 'grok-desktop-usage.jsonl'
    # CC Switch empties the file when it imports. Stop at 5 MB in case it is gone.
    if (-not (Test-Path -LiteralPath $out) -or (Get-Item -LiteralPath $out).Length -lt 5MB) {
      # Another turn, or the import, may hold the file for a moment.
      for ($try = 0; $try -lt 10; $try++) {
        try {
          [IO.File]::AppendAllText($out, $line)
          break
        } catch [IO.IOException] {
          Start-Sleep -Milliseconds 50
        }
      }
    }
  }
} catch { }
'{}'
exit 0
