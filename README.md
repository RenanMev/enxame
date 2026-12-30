<p align="center">
  <img src="docs/imagens/abertura.svg" width="100%" alt="Enxame: uma branch se divide em três cópias, um agente trabalha em cada uma e o trabalho volta para a branch">
</p>

<p align="center">
  <a href="https://github.com/RenanMev/enxame/releases/latest"><img src="https://img.shields.io/github/v/release/RenanMev/enxame?label=vers%C3%A3o&color=e0966e&labelColor=161618" alt="Última versão"></a>
  <a href="https://github.com/RenanMev/enxame/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/RenanMev/enxame/ci.yml?branch=main&label=CI&labelColor=161618" alt="Estado do CI"></a>
  <img src="https://img.shields.io/badge/Linux-.deb-8fc79a?labelColor=161618" alt="Linux: .deb">
  <img src="https://img.shields.io/badge/Windows-pr%C3%A9via-82aadc?labelColor=161618" alt="Windows: prévia">
  <a href="LICENSE"><img src="https://img.shields.io/badge/licen%C3%A7a-uso%20n%C3%A3o%20comercial-a5a5ad?labelColor=161618" alt="Licença: uso não comercial"></a>
</p>

<p align="center">
  <a href="#instalar"><b>Instalar</b></a> ·
  <a href="#o-que-ele-faz"><b>O que ele faz</b></a> ·
  <a href="docs/manual.md"><b>Manual</b></a> ·
  <a href="CHANGELOG.md"><b>Mudanças</b></a> ·
  <a href="#compilar"><b>Compilar</b></a>
</p>

O Enxame é um terminal feito para trabalhar com vários agentes de código de uma vez. Cada um roda num terminal de verdade e, se você quiser, numa cópia própria do projeto (um worktree do git), então um não pisa no trabalho do outro.

Ele abre o programa oficial de cada agente, com o login que você já fez nele. Não lê nem guarda esse login.

<p align="center">
  <img src="docs/imagens/demonstracao.webp" width="100%" alt="Quatro agentes trabalhando ao mesmo tempo; um faz uma pergunta e é respondido; depois aparecem as alterações, o quadro de tarefas e um fluxo">
</p>
<p align="center"><sub>Gravação do app de verdade. As falas dos agentes seguem um roteiro de demonstração.</sub></p>

## Instalar

Baixe na [página da última versão](https://github.com/RenanMev/enxame/releases/latest).

### Linux (Debian 12, Ubuntu 22.04 ou mais novos)

```sh
sudo apt install ./enxame_*_amd64.deb
```

Precisa de um driver Vulkan, que quase todo computador com ambiente gráfico já tem.

### Windows 10 e 11 (prévia)

1. Instale o [Git para Windows](https://git-scm.com/download/win). Os terminais do Enxame usam o Git Bash que vem nele.
2. Rode `enxame-*-windows-x64-instalador.exe`. Ele não pede administrador. Se preferir não instalar, extraia o `.zip` e abra o `enxame-app.exe`.

O instalador ainda não é assinado, então o Windows pode mostrar “O Windows protegeu o computador”. Antes de continuar, você pode comparar o arquivo com o `SHA256SUMS` da versão.

### Depois

Os agentes são instalados à parte. O Enxame já conhece Claude Code, Codex, Cursor, Kiro, Gemini, Copilot e OpenCode, e você pode acrescentar outros em **Agentes**.

## O que ele faz

<table>
<tr>
<td width="50%" valign="top">

### Agentes em paralelo
Cada terminal pode ter a própria cópia e a própria branch. Mande o mesmo pedido a vários agentes e fique com o melhor resultado.

</td>
<td width="50%" valign="top">

### Você só vai aonde precisam de você
A barra lateral mostra quem trabalha, quem terminou e quem perguntou. Dá para responder dali mesmo.

</td>
</tr>
<tr>
<td valign="top">

### Do diff ao PR
Veja as mudanças, comente nas linhas, faça o commit, envie a branch e abra o PR. Cada passo só roda com o seu clique.

</td>
<td valign="top">

### Fluxos
Encadeie etapas: um agente faz, outro revisa, um teste confere. O que não passa volta, até o limite que você definir.

</td>
</tr>
<tr>
<td valign="top">

### Ralph
Um agente repete a tarefa até o teste passar, com limite de tentativas e de prazo.

</td>
<td valign="top">

### Quadro de tarefas
Um por projeto, que você e os agentes leem. Um agente pode pilotar o quadro com até 3 ajudantes; dar por feito é só com você.

</td>
</tr>
</table>

```mermaid
flowchart LR
  T([Tarefa]) --> F[Um agente faz] --> R{Outro revisa}
  R -- pede ajustes --> F
  R -- aprovado --> V[O teste confere]
  V -- falhou --> F
  V -- passou --> P([Você decide])
```

## Primeiros passos

1. Abra a pasta de um projeto com <kbd>Ctrl</kbd> <kbd>Shift</kbd> <kbd>O</kbd>.
2. Crie um terminal com <kbd>Ctrl</kbd> <kbd>Shift</kbd> <kbd>N</kbd> e escolha o agente e se ele terá cópia própria.
3. Quando alguém precisar de você, <kbd>Ctrl</kbd> <kbd>Shift</kbd> <kbd>J</kbd> leva até lá.

| Atalho | O que faz |
| --- | --- |
| <kbd>Ctrl</kbd> <kbd>Shift</kbd> <kbd>P</kbd> | Buscar terminal ou comando |
| <kbd>Ctrl</kbd> <kbd>Shift</kbd> <kbd>T</kbd> | Abrir um shell |
| <kbd>Ctrl</kbd> <kbd>Shift</kbd> <kbd>D</kbd> | Ver as alterações |
| <kbd>Ctrl</kbd> <kbd>Shift</kbd> <kbd>L</kbd> | Deixar o próximo pedido na fila |
| <kbd>Ctrl</kbd> <kbd>Shift</kbd> <kbd>F</kbd> | Fluxos |

Todos os atalhos e o que cada tela faz estão no [manual](docs/manual.md).

## Agentes que conversam entre si

Num terminal do Enxame, o comando `enxame` deixa um agente ver os outros do mesmo projeto e mandar pedidos a eles:

```sh
enxame listar                 # quem está aberto e como está
enxame enviar 4 'revise isto' # põe um pedido na fila do terminal 4
enxame quadro                 # as tarefas do projeto
```

Para ensinar isso ao seu agente, instale a skill no projeto:

```sh
npx skills add RenanMev/enxame-skill
```

## Compilar

Precisa do [rustup](https://rustup.rs), que baixa sozinho a versão certa do Rust.

**Linux**

```sh
sudo apt install build-essential dpkg-dev cmake pkg-config libxkbcommon-dev libxkbcommon-x11-dev \
  libwayland-dev libx11-xcb-dev libfontconfig-dev libfreetype-dev
cargo run --release
packaging/deb.sh   # gera dist/*.deb
```

**Windows**, com o Visual Studio Build Tools (C++ e SDK do Windows):

```powershell
cargo build --release --features windows-app
packaging\windows\pacotes.ps1   # gera o instalador e o .zip em dist\
```

O app é escrito em Rust com [GPUI](https://www.gpui.rs), a biblioteca de interface do Zed. Para contribuir, leia [CONTRIBUTING.md](CONTRIBUTING.md).

## Licença

Gratuito para fins não comerciais, nos termos da [Licença de Uso Não Comercial do Enxame](LICENSE): você pode usar, modificar e compartilhar, mas não vender nem cobrar pelo acesso. As versões até a 0.1.2 saíram sob a licença MIT e continuam com ela.

As fontes Inter e JetBrains Mono seguem a SIL Open Font License, em `assets/fonts/`. Os logos em `assets/agentes/` são marcas dos seus donos e servem só para identificar cada agente. O Enxame não é afiliado a eles.
