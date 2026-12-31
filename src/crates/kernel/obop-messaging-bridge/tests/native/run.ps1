# Test-only: real local OBOP HTTP instance, fresh isolated SQLite databases, no provider API calls.
$ErrorActionPreference='Stop'
$root=(Resolve-Path (Join-Path $PSScriptRoot '../../../../../..')).Path
$cli=if($env:OBOP_FIXTURE_CLI){$env:OBOP_FIXTURE_CLI}else{(Get-Command obop).Source}
$port=17897
if(Get-NetTCPConnection -LocalPort $port -State Listen -ErrorAction SilentlyContinue){throw 'Fixture listener occupied; leave it alone.'}
$dir=Join-Path ([System.IO.Path]::GetTempPath()) ('obop-provider-fixture-'+[guid]::NewGuid());New-Item -ItemType Directory -Force $dir|Out-Null
$priorSecret=$env:OBOP_SECRET_KEY;$priorPublic=$env:OBOP_PUBLIC_URL;$priorPort=$env:OBOP_FIXTURE_PORT;$priorLoopback=$env:OBOP_CONNECTORS_ALLOW_LOOPBACK
$p=$null;Push-Location $dir
try {
 foreach($provider in @('discord','telegram','whatsapp','instagram')){$db="sqlite://$provider.db";& $cli modules install "$root/src/packages/${provider}_connector.toml" --db $db;if($LASTEXITCODE){throw "Standalone install failed: $provider"}}
 $db='sqlite://extensions.db';foreach($provider in @('discord','telegram','whatsapp','instagram')){& $cli modules install "$root/src/packages/${provider}_connector.toml" --db $db;if($LASTEXITCODE){throw "Combined install failed: $provider"}}
 $groups='platform.admin,base.user,connectors.admin,connectors.user,discord_connector.publisher,telegram_connector.publisher';if($env:OBOP_FIXTURE_OBSERVABILITY -eq 'true'){$groups+=',observability.user,observability.manager'};foreach($provider in @('discord','telegram','whatsapp','instagram')){foreach($role in @('reader','manager','operator','ingest','receipt_publisher')){$groups+=",${provider}_connector.$role"}}
 'OBOP-test-only-LongPass-2026'|& $cli admin create fixture-admin --groups $groups --db $db;if($LASTEXITCODE){throw 'Fixture admin failed'}
 'OBOP-test-only-LongPass-2026'|& $cli admin create fixture-reader --groups 'discord_connector.reader,telegram_connector.reader,whatsapp_connector.reader,instagram_connector.reader' --db $db;if($LASTEXITCODE){throw 'Fixture reader failed'}
 $env:OBOP_SECRET_KEY='synthetic-obop-test-key-please-never-use-in-production-2026';$env:OBOP_PUBLIC_URL="http://127.0.0.1:$port";$env:OBOP_FIXTURE_PORT=$port;if($env:OBOP_FIXTURE_PUBLIC_ROUTE -eq 'true'){$env:OBOP_CONNECTORS_ALLOW_LOOPBACK='1'}
 $p=Start-Process -FilePath $cli -ArgumentList @('serve','--addr',"127.0.0.1:$port",'--db',$db) -WorkingDirectory $dir -WindowStyle Hidden -PassThru -RedirectStandardOutput (Join-Path $dir 'stdout.log') -RedirectStandardError (Join-Path $dir 'stderr.log')
 $ready=$false;for($n=0;$n -lt 60;$n++){if($p.HasExited){throw 'Fixture exited'};try{if((Invoke-WebRequest "http://127.0.0.1:$port/healthz" -TimeoutSec 5 -UseBasicParsing).StatusCode -eq 200){$ready=$true;break}}catch{};Start-Sleep -Milliseconds 500}
 if(!$ready){throw 'Fixture not ready'};python (Join-Path $PSScriptRoot 'fixture.py');if($LASTEXITCODE){throw 'Native extension fixture failed'}
} finally {if($p -and !$p.HasExited){Stop-Process -InputObject $p;$p.WaitForExit(5000)|Out-Null};$env:OBOP_SECRET_KEY=$priorSecret;$env:OBOP_PUBLIC_URL=$priorPublic;$env:OBOP_FIXTURE_PORT=$priorPort;$env:OBOP_CONNECTORS_ALLOW_LOOPBACK=$priorLoopback;Pop-Location}
