# Instala o pacote, abre o app numa área de trabalho de verdade, digita num terminal dele e
# confere a resposta. Usado pelo CI: apaga os dados do Enxame deste usuário.
$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..\..')
if (-not $env:CI) { throw 'Só para o CI: apagaria os seus dados do Enxame.' }
$out = New-Item -ItemType Directory -Force conferencia
Add-Type -AssemblyName System.Windows.Forms, System.Drawing

function Foto($name) {
    $area = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $image = New-Object System.Drawing.Bitmap $area.Width, $area.Height
    $graphics = [System.Drawing.Graphics]::FromImage($image)
    $graphics.CopyFromScreen($area.Location, [System.Drawing.Point]::Empty, $area.Size)
    $image.Save((Join-Path $out "$name.png"))
    $graphics.Dispose(); $image.Dispose()
}
function Ate($seconds, $what, [scriptblock]$test) {
    $end = (Get-Date).AddSeconds($seconds)
    while ((Get-Date) -lt $end) {
        $found = & $test
        if ($found) { return $found }
        Start-Sleep -Milliseconds 300
    }
    Foto 'falha'
    throw "Não aconteceu em $seconds s: $what"
}
function Fechar {
    Get-Process enxame -ErrorAction SilentlyContinue | ForEach-Object { $_.CloseMainWindow() | Out-Null }
    Ate 15 'o app fechar' { -not (Get-Process enxame -ErrorAction SilentlyContinue) } | Out-Null
}

# 1. Instala sem perguntas e sem administrador.
$setup = Get-ChildItem dist\*-instalador.exe
Start-Process $setup -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART' -Wait
$folder = "$env:LOCALAPPDATA\Programs\Enxame"
$exe = "$folder\enxame.exe"
& $exe --version
if ($LASTEXITCODE) { throw 'enxame --version falhou' }

# 2. A primeira abertura cria o banco.
$data = "$env:APPDATA\enxame"
Start-Process "$folder\enxame-app.exe"
Ate 60 'o banco aparecer' { Test-Path "$data\enxame.db" } | Out-Null
Ate 60 'a janela aparecer' { (Get-Process enxame).MainWindowHandle -ne 0 } | Out-Null
Start-Sleep 4
Foto '1-vazio'
Fechar

# 3. Um projeto git, com espaço e acento no nome.
$project = "$env:TEMP\Minha loção"
New-Item -ItemType Directory -Force $project | Out-Null
git -C $project init -q
git -C $project -c user.name=CI -c user.email=ci@example.invalid commit -q --allow-empty -m inicio
if ($LASTEXITCODE) { throw 'o projeto de teste não foi criado' }
$insert = 'import sqlite3,sys; d=sqlite3.connect(sys.argv[1]); ' +
    'd.execute("INSERT INTO project (name, path) VALUES (?, ?)", ("loja", sys.argv[2])); d.commit()'
python -c $insert "$data\enxame.db" $project
if ($LASTEXITCODE) { throw 'o projeto não entrou no banco' }

# 4. Abre um shell pelo atalho e usa o comando `enxame` dentro dele.
Start-Process "$folder\enxame-app.exe"
$window = Ate 60 'a janela voltar' {
    $p = Get-Process enxame -ErrorAction SilentlyContinue | Where-Object MainWindowHandle -ne 0
    if ($p) { $p.Id }
}
Start-Sleep 4
$shell = New-Object -ComObject WScript.Shell
$shell.AppActivate($window) | Out-Null
Start-Sleep 1
[System.Windows.Forms.SendKeys]::SendWait('^+t')
Start-Sleep 6
Foto '2-shell'
[System.Windows.Forms.SendKeys]::SendWait('ls -q .. > nomes.txt; enxame listar > saida.txt 2>&1; echo "codigo $?" >> saida.txt; ls -la{ENTER}')
$answer = Ate 40 'o terminal responder' {
    $text = Get-Content "$project\saida.txt" -Raw -ErrorAction SilentlyContinue
    if ($text -match 'codigo \d+') { $text }
}
Start-Sleep 1
Foto '3-resposta'
$answer
if ($answer -notmatch 'codigo 0') { throw 'enxame listar não funcionou dentro do terminal' }

# Sem um idioma UTF-8, o `ls -q` troca cada acento por `?`.
if ((Get-Content "$project\nomes.txt" -Raw -Encoding utf8) -notmatch 'Minha loção') {
    throw 'os acentos não aparecem no terminal'
}

# 5. Fechar o app encerra o que ele abriu.
Fechar
Start-Sleep 2
if (Get-Process bash -ErrorAction SilentlyContinue) { throw 'sobrou um shell aberto' }
'Tudo certo.'
