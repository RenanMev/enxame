# Enxame

Terminais e agentes de código em paralelo, cada um numa cópia própria do projeto (um worktree do git), se você quiser. Você escolhe o que roda em cada terminal: seu shell ou um agente, com o modelo que preferir. Escrito em Rust com GPUI, a biblioteca de interface do editor Zed.

O Enxame abre o programa oficial de cada agente, com o login que você já fez nele. Ele não lê nem guarda esse login.

## Instalar

Gere o pacote (veja abaixo) e instale:

```sh
sudo apt install ./dist/enxame_*.deb
```

Precisa de Linux com driver Vulkan. Os agentes são instalados à parte.

## Compilar

Precisa do [rustup](https://rustup.rs), que baixa sozinho a versão certa do Rust.

```sh
sudo apt install build-essential dpkg-dev cmake pkg-config libxkbcommon-dev libxkbcommon-x11-dev \
  libwayland-dev libx11-xcb-dev libfontconfig-dev libfreetype-dev
cargo run --release
packaging/deb.sh   # gera dist/*.deb
```

## Atalhos

| Atalho | O que faz |
| --- | --- |
| Ctrl Shift N | Novo terminal |
| Ctrl Shift I | Começar de uma issue do GitHub |
| Ctrl Shift S | Pedidos salvos: enviar ao agente aberto ou inserir no pedido |
| Ctrl Shift J | Ir para o próximo que espera você: primeiro as perguntas, depois as falhas e por fim quem terminou |
| Ctrl Shift P | Buscar terminal ou comando |
| Ctrl Shift D | Alterações |
| Ctrl Shift G | Commitar (abre as alterações na mensagem) |
| Ctrl Shift Y | Abrir no editor o arquivo das alterações |
| Ctrl Shift L | Fila de pedidos do agente |
| Ctrl Shift T | Abrir shell: nova aba no terminal atual ou, sem nenhum aberto, um shell no projeto |
| Ctrl Shift W | Fechar aba |
| Ctrl Shift X / Z | Dividir a tela à direita / embaixo (de novo desfaz) |
| Alt ← → ↑ ↓ | Trocar de painel, com a tela dividida |
| Ctrl Shift K | Buscar no terminal (Enter sobe, Shift Enter desce, Esc fecha) |
| Ctrl Tab / Ctrl Shift Tab | Próxima aba / aba anterior |
| Ctrl Shift ↑ ↓ | Trocar de terminal |
| Alt 1 a 9 | Ir direto a um terminal (segure Alt para ver os números) |
| Ctrl Shift R | Renomear o terminal (ou dois cliques no nome, na lista do projeto) |
| Ctrl Shift E | Abrir a pasta do terminal |
| Ctrl Shift O | Abrir projeto |
| Ctrl Shift M | Comandos do projeto |
| Ctrl Shift A | Arquivar o terminal |
| Ctrl Shift F | Fluxos |
| Ctrl Shift H | Agentes |
| Ctrl Shift B | Barra lateral |
| Ctrl Shift C / V | Copiar / colar no terminal |
| Shift PgUp / PgDn | Rolar o terminal |
| Ctrl Shift Q | Sair |
| Ctrl Enter | Confirmar a janela aberta |
| Delete, Ctrl Z, Ctrl Shift Z | No quadro de fluxos: apagar etapa, desfazer, refazer |
| Ctrl + / − / 0 | Tamanho da letra |

Shift com o mouse seleciona texto mesmo quando o agente usa o mouse. Ctrl com clique abre links.
Solte arquivos num terminal para colar o caminho, ou pastas na barra lateral para abrir projetos.

## Entregar

No rodapé de **Alterações**, um botão acompanha o trabalho: **Commitar**, **Enviar branch**, **Abrir PR** e **Ver PR**. Cada passo só roda com o seu clique, a mensagem e a descrição são editáveis e o push nunca é forçado. O PR usa o [GitHub CLI](https://cli.github.com) já logado.

Passe o mouse numa linha do diff para comentar e depois envie tudo ao agente de uma vez. Os comentários ficam só na memória: fechar o Enxame os descarta.

Dois cliques num arquivo ou numa linha abrem o editor (VS Code, Cursor, Zed, VSCodium, Sublime, IntelliJ, ou o de `$VISUAL`/`$EDITOR` se tiver janela).

## Começar um terminal

- **Shell direto**: passe o mouse no projeto, na barra lateral, e clique em **Abrir shell neste projeto**. Ele abre na pasta do projeto, com ou sem git, sem formulário e sem worktree. Para escolher agente, modelo ou cópia própria, use **Novo terminal** (Ctrl Shift N).
- **Comparar agentes** (ou Ctrl clique num segundo agente): o mesmo pedido vai para vários, cada um no seu worktree, e cada um consome a própria assinatura. **Comparar** mostra as tentativas lado a lado; “Ficar com esta” guarda a escolha, e remover as outras passa pela confirmação de sempre.
- **De uma issue**: lista as issues abertas pelo [`gh`](https://cli.github.com) (com `gh auth login` feito) e preenche nome, branch e pedido. Nada é enviado sem você mandar. O texto da issue vai delimitado, como descrição do problema.
- **Pedidos salvos**: quatro vêm prontos; dá para criar, editar e apagar. Nada é enviado por cima de uma pergunta aberta ou de um rascunho.

## Sem abrir o terminal

- Quando um agente pergunta algo, a linha dele em **Ativos** mostra a pergunta e, se o menu for reconhecido, as opções como botões. Nada é respondido sozinho, e se a tela tiver mudado nada é enviado.
- **Fila** (Ctrl Shift L): escreva o próximo pedido enquanto o agente trabalha; ele é enviado quando o agente termina. Depois de reabrir o Enxame, ou de o agente ser encerrado, a fila fica pausada até você retomar.
- Em **Ativos**, o tempo ao lado do nome diz há quanto o agente está naquele estado.

## Uso da assinatura

No rodapé da barra lateral, quanto do Claude Code e do Codex já foi usado, pelo limite mais apertado de cada um. Clique para ver sessão, semana e quando voltam. Os números vêm dos próprios programas, a cada 5 minutos com a janela à frente, sem gastar tokens; a partir de 90% o Enxame avisa uma vez.

## Fluxos

Um fluxo encadeia agentes: um faz, outro revisa, outro abre o PR. Desenhe em **Fluxos** (três já vêm prontos) e escolha o fluxo ao abrir um terminal.

- Etapas: agente, comando (`npm test`), você confere e juntar. Uma saída ligada a mais de uma etapa divide o trabalho em caminhos paralelos, que precisam terminar numa etapa Juntar.
- Em cada etapa de agente, **Conversa** permite escolher **Nova conversa** ou **Continuar de** uma etapa anterior. O cartão mostra a escolha. Continuar reutiliza o histórico e o terminal, com as instruções da nova etapa; só vale na mesma sequência, com o mesmo agente e modelo. Para revisão independente, escolha Nova conversa. Se o terminal anterior foi fechado, uma conversa nova recebe a tarefa e o resumo, e o app avisa. Fluxos antigos mantêm conversas separadas até você configurar essa opção.
- Cada caminho paralelo trabalha num worktree próprio. Ao juntar, os commits voltam para a branch da tarefa; se houver conflito, o agente escolhido na etapa Juntar resolve.
- **Preparo** são comandos, um por linha, que rodam em cada cópia nova, como `cp "$PROJETO/.env" .` e `npm install`. Cada linha roda no seu shell, então `cd` e variáveis não passam para a seguinte.
  - Antes de rodar, a janela mostra a origem, a pasta e os comandos, e você aprova. A aprovação vale para aquele projeto, remoto `origin` e texto; mudou um deles, ela é pedida de novo. O conteúdo dos scripts que o preparo chama não é conferido. Sem aprovar, nenhuma cópia é criada, e o shell do projeto continua à disposição. O Piloto e o Quadro dependem da mesma aprovação.
  - Se uma linha falhar, a cópia fica em `.enxame/` com o que você tiver mudado nela, e a mensagem diz a etapa e a pasta. Tentar de novo, com o mesmo nome e do mesmo commit, continua nela sem repetir as linhas que já terminaram.
- Cada cópia de fluxo recebe uma porta sugerida, a partir de 4100 e diferente da de qualquer outra cópia dos projetos abertos no Enxame, na variável `PORTA` do preparo e dos terminais dela. O topo da tarefa mostra a porta e só diz “servidor ativo” quando um processo daquela cópia está escutando nela. Se outro programa a ocupar, dá para pedir outra; nenhum processo é encerrado.
- Cada agente avisa que terminou por um comando que o Enxame cria em `.enxame/`, fora do git. Se ele parar sem avisar, recebe um lembrete; se continuar parado, o fluxo chama você. Perguntas e permissões sempre esperam a sua resposta.
- Revisões e testes podem devolver o trabalho até o limite de cada etapa (3, se você não mudar).
- **Ralph** na barra do shell e **Começar Ralph** na paleta abrem uma prévia de objetivo, agente, teste, cópia, base, prazo e tentativas. **Conferir comando e base** não inicia nada; **Iniciar Ralph** confirma. Mudar um campo exige conferir novamente. O shell fica à frente, com o rascunho intacto; a aba Ralph acompanha estado, tentativa e causa da parada. **Voltar ao shell** retorna ao terminal inicial. **Pausar** suspende novos disparos; programas já abertos podem continuar rodando. Ao retomar, o resultado de um teste que acabou durante a pausa é aproveitado. **Abrir registro** mostra resumos e resultados, sem a saída dos programas.
- **Novo Ralph** em Fluxos cria um fluxo de um agente e um teste, para uma tarefa por vez. Você escolhe o comando do teste e quantas tentativas cabem no total (3, se você não mudar; 1 é uma só, sem volta). O teste só roda depois do aviso do agente, e só a saída 0 encerra. A cada falha o agente recomeça numa conversa nova, na mesma pasta, com o fim da saída do teste. Quando as tentativas acabam, o fluxo chama você e o trabalho fica na branch.
  - Ele também para e chama você quando o teste falha duas vezes seguidas do mesmo jeito (horas, durações e caminhos temporários não contam), quando o comando do teste não existe ou não pode ser executado (não gasta tentativa) e quando o prazo acaba (60 minutos de trabalho, se você não mudar; a espera por você não conta). Dá para escrever uma nova hipótese, rodar só o teste ou dar mais prazo. Nenhum processo é encerrado pelo prazo.
  - Se o agente tem o próprio loop, ligue **Já repete sozinho** em Agentes: o Enxame não começa um Ralph com ele.
- **Cancelar fluxo**, no painel da execução, impede qualquer etapa nova. Os terminais, os arquivos e os commits continuam onde estão.
- O fluxo em andamento usa uma cópia do desenho: editar depois não muda o que já começou.
- Se o Enxame fechar no meio, o fluxo volta pausado. As tentativas gastas e o prazo continuam contando, e nada recomeça sozinho. Ao retomar, o Enxame confere a pasta, a branch, os commits e os processos. Se algo mudou, ou se não dá para saber como um comando terminou, ele mostra o motivo e espera você conferir de novo, continuar assim mesmo ou cancelar. Sem a pasta, ou com o processo ainda aberto, não dá para continuar. A saída dos testes não é gravada.

Fluxos exigem um projeto git com pelo menos um commit.

## O que cada agente oferece

Em **Agentes** (Ctrl Shift H), cada um mostra se a configuração é de fábrica ou o que você mudou, e quatro recursos: modelo, ID de sessão, eventos e uso.

- **Verificado**: o fabricante documenta o recurso; **fonte** abre a página. Não quer dizer que a sua versão foi testada, nem que o Enxame já o usa.
- **Desconhecido**: sem confirmação. É sempre assim num agente próprio ou com o comando trocado. O Enxame não acrescenta `--model` nem outra opção por conta própria; o que você escrever nos argumentos continua valendo.
- **Ausente**: não existe, como no shell.

A versão só é lida quando você clica em **Verificar versão**, que executa o agente com `--version`, por até 5 segundos e sem as chaves de API. O login não é lido.

## Controle pelos agentes

Num terminal aberto pelo Enxame, o comando `enxame` fala com o app. Diga ao agente que ele existe, por exemplo no `AGENTS.md` do projeto: "use `enxame ajuda` para trabalhar com os outros agentes".

| Comando | O que faz |
| --- | --- |
| `enxame listar` | Os terminais do projeto e como cada um está |
| `enxame ler 4 --linhas 40` | O fim do texto de um terminal |
| `enxame mudancas 4` | Os arquivos que ele mudou |
| `enxame enviar 4 'pedido'` | Põe um pedido na fila do agente, com o nome de quem mandou |
| `enxame esperar 4 --ate 5m` | Espera o agente ficar livre |
| `enxame abrir --agente codex 'pedido'` | Abre outro agente, se você confirmar |

- Cada terminal só alcança os do mesmo projeto. Responder perguntas, remover terminais, fazer push e abrir PR ficam de fora.
- Um terminal manda até 30 pedidos por hora e mantém até 3 abertos por ele. Quem foi aberto por um agente não abre outros.
- Um pedido de outro agente só ganha o Enter depois que o texto aparece no campo. Se não aparecer, a fila para e chama você. Um agente que não aceita colagem marcada só recebe pelo seu clique em enviar.
- `ler` mostra tudo o que está no terminal, inclusive no seu shell. Não deixe senhas na tela.
- Os pedidos passam por arquivos em `.enxame/`, na pasta do terminal, porque o isolamento do Codex e o do Claude Code não deixam usar um socket. Com o agente em modo somente leitura, o controle não funciona.
- O agente pode pedir a sua permissão para rodar `enxame`, como para qualquer comando.

## Quadro de tarefas

Cada projeto pode ter um quadro, para você e os agentes saberem o que falta, quem está com o quê e o que já se descobriu. Ele vem desligado: passe o mouse no projeto, na barra lateral, e clique no ícone de colunas.

- Uma tarefa tem descrição, critérios de pronto, dependências e anotações. Ela também pode nascer de uma issue do GitHub; o quadro não escreve de volta no GitHub.
- O botão de play da tarefa abre o formulário de novo terminal já preenchido. O terminal criado fica com a tarefa, que vai para Fazendo.
- Arraste para mudar de coluna. De volta para A fazer, a tarefa fica livre para outro agente.
- Em **Configurar** você renomeia, reordena e cria colunas. As quatro de fábrica não podem ser apagadas, porque os comandos dos agentes dependem delas.
- O quadro é um só para todos os worktrees do projeto. Desligar guarda as tarefas.

| Comando | O que faz |
| --- | --- |
| `enxame quadro` | As tarefas, por coluna, e quais estão livres |
| `enxame tarefa` ou `enxame tarefa 12` | A do próprio terminal, ou a de número 12, com as anotações |
| `enxame tarefa pegar 12` | Fica com ela, se estiver livre e sem dependência aberta |
| `enxame tarefa anotar 'texto'` | Deixa uma anotação para quem continuar |
| `enxame tarefa pronta 'resumo'` | Manda para Revisão |
| `enxame tarefa soltar 'motivo'` | Devolve para A fazer |
| `enxame tarefa criar 'título'` | Sugere uma tarefa, que só vale depois que você aceitar |

Um agente trabalha numa tarefa por vez e nunca dá uma por feita: isso é com você. Quem é aberto pelo play já recebe essas instruções. Para os outros, ponha no `AGENTS.md` do projeto: "antes de começar, veja `enxame quadro`".

## Skill para os agentes

A skill `enxame` ensina o agente a usar o quadro, seguir um fluxo conforme o tipo da tarefa, planejar e pilotar várias tarefas com ajudantes. Para instalar no projeto:

```bash
npx skills add RenanMev/enxame-skill
```

Com `-g`, ela vale para todos os seus projetos. `npx skills update enxame` atualiza e `npx skills remove enxame` tira. Depois, peça no terminal: "faz as tarefas do quadro, pode ir sozinho".

A skill orienta, mas não obriga. Para garantir a ordem das etapas, use um fluxo.

### O agente que pilota

Com o quadro ligado, um agente num terminal com cópia própria pode mandar um fluxo fazer cada tarefa: `enxame tarefa executar 3 --fluxo Bug`. Os ajudantes aparecem embaixo dele na barra, com a etapa em que estão.

- Na primeira vez o Enxame pergunta. "Deixar abrir" vale para até 3 ajudantes ao mesmo tempo, até você cancelar na linha dele ou fechar o terminal.
- Só os fluxos com "Agentes podem usar" ligado servem. Simples, Bug e Completo já vêm assim, e nenhum sobe PR.
- Na tarefa, você pode escolher o fluxo ou deixar o agente escolher.
- Ele junta cada trabalho na própria branch, e o Enxame confere no git antes de liberar o que dependia daquilo. Dar por feito, juntar na branch principal e abrir PR continuam com você.

## Conflitos, comandos e arquivo

- Quando dois terminais do mesmo projeto mudam o mesmo arquivo, a barra lateral e o topo do terminal mostram um aviso que abre as alterações. Com a mesma base, o aviso distingue trechos sobrepostos, arquivo inteiro (criado, apagado, renomeado ou binário) e linhas separadas. Com bases diferentes, informa apenas o caminho em comum; conteúdo idêntico tem indicação discreta. Dois escritores na mesma pasta, inclusive por links simbólicos, recebem um único aviso de **Pasta compartilhada**, mesmo sem git. Nenhuma edição é bloqueada. Com a janela ativa, sinais existentes são conferidos a cada dez segundos: desaparecem ao desfazer ou juntar as mudanças; terminais arquivados saem do aviso.
- Cada projeto guarda comandos como Rodar ou Testar. **Ctrl Shift M** roda um deles na pasta do terminal atual, numa aba que mostra se deu certo. As sugestões vêm de `package.json`, `Cargo.toml`, `Makefile` e `pyproject.toml`, e nada roda sem você escolher.
- Marque **Verifica o código** num comando, como o dos testes, e o painel de alterações diz quanto o resultado vale para o código daquele terminal: ausente, rodando, passou, falhou, interrompido ou desatualizado. Só o código de saída decide, sem modelo nenhum. Qualquer mudança em arquivo do git, com ou sem `git add`, ou em arquivo novo deixa o resultado desatualizado; se o código mudar durante a execução, ele não vale para versão nenhuma. Fechar a aba, usar Ctrl C ou sair do app conta como interrompido. O Enxame guarda o comando, a pasta, a versão e o resultado, nunca a saída.
- Arquivar tira o terminal da lista sem apagar worktree, branch nem conversa. Ele fica em **Arquivados**, no fim da barra lateral, e continua aparecendo na busca.

## Onde ficam as coisas

- `~/.local/share/enxame/enxame.db`: projetos, terminais, fluxos e seu andamento, comandos, resultados das verificações, filas, quadros e pedidos salvos
- `~/.local/share/enxame/janela.json`: tamanho da janela e preferências
- `~/.local/share/enxame/bashrc.sh`: carrega o seu `~/.bashrc` e mostra a pasta do projeto no prompt do bash
- `<projeto>/.enxame/`: as cópias de trabalho e os pedidos entre terminais, fora do git do projeto
- `~/.config/enxame/harnesses.json`: agentes que você mudou ou criou

Remover um terminal apaga a pasta do worktree, inclusive arquivos ignorados pelo git, mas a branch `enxame/...` e os commits ficam no repositório. Apagar a pasta do projeto, ou rodar `git clean -ffdx` nela, apaga também as cópias.

## Limites conhecidos

- O estado do agente é deduzido do que aparece no terminal, então pode errar. “Pausa estimada” só quer dizer que ele parou de escrever: num fluxo, uma etapa só termina com o aviso do agente, o teste ou a sua decisão.
- Uma cópia parte do último commit. **Novo terminal** mostra esse commit e os nomes do que fica fora, mas não leva mudanças sem commit.
- Arquivos ignorados pelo git, como `.env` e `node_modules`, não vão para o worktree. Num fluxo, o campo **Preparo** pode copiá-los ou instalar tudo, depois de aprovado. Worktrees avulsos e **Comparar agentes** não rodam o Preparo nem recebem porta.
- **Verifica o código** não enxerga o que o git ignora, como `.env` e dependências instaladas, nem variáveis de ambiente. Também não percebe um arquivo que mudou e voltou ao que era durante a execução. Um submódulo com mudanças sem commit deixa o resultado sempre desatualizado. Sem git, o comando roda, mas não deixa resultado no painel.
- Juntar o PR ou fazer o merge da branch continua com você.

## Licença

O Enxame é gratuito para fins não comerciais. Você pode usar, modificar e compartilhar o programa gratuitamente sob os termos da [Licença de Uso Não Comercial do Enxame](LICENSE). A licença proíbe vender o programa, cobrar pelo acesso a ele ou usá-lo para desenvolver, operar ou comercializar produtos ou serviços com finalidade comercial.

As fontes Inter e JetBrains Mono seguem a SIL Open Font License, em `assets/fonts/`. Os logos em `assets/agentes/` são marcas dos seus donos e servem só para identificar cada agente.


### Observar sinais do agente (opcional)

Em **Agentes**, clique em **Verificar versão** do Claude Code e depois ligue a observação.
A opção vem desligada, inclusive para configurações antigas. O contrato conferido é o do
Claude Code **2.1.358**; outras versões precisam de nova validação. A conferência executa
somente `--version`. O programa e seu caminho real ficam ligados à escolha: trocar o
comando desliga a observação. Mudar o destino, o tamanho ou a data de modificação do
programa impede a injeção até uma nova conferência.

Ao abrir uma nova aba de agente ou de etapa, o Enxame soma `--plugin-dir` aos argumentos
existentes. O plugin fica em `observe/claude` dentro da pasta de dados do Enxame. Nenhum
hook é gravado em `~/.claude`, `~/.codex` ou no projeto; os plugins e as configurações da
pessoa continuam presentes. Os hooks são comandos de observação que sempre saem com zero,
sem resposta de permissão. Se uma política do CLI impedir o plugin, a heurística do
terminal continua funcionando.

O hook lê um JSON de até 1 MiB e descarta prompt, resposta, comando e caminho de histórico.
Só repassa evento, sessão, turno e identificador de subagente ao canal temporário da aba,
com teto de 4 KiB. Os sinais são consumidos uma vez, não vão ao banco e não conferem o
resultado do trabalho. **Permissão** significa que o agente pediu ajuda; **fim de turno**
não aprova a etapa nem substitui o teste. Sessões antigas, eventos de outra aba/projeto,
pacotes inválidos e duplicados são descartados. O fim de um subagente não encerra o principal.
O canal associa processos locais do mesmo usuário; não é uma fronteira contra um processo
que já consiga ler o ambiente desse usuário.

Para desligar, desmarque a opção em Agentes: as abas abertas deixam de entregar sinais e
as novas não carregam o plugin. O arquivo do plugin pode ser removido com todas essas abas
fechadas (a próxima ativação o recria); a configuração do CLI não precisa ser restaurada.

O **Codex está indisponível para ativação** nesta entrega. Seus eventos são cobertos por
fixtures sanitizadas, mas a injeção somente por execução, mantendo a revisão e confiança dos
hooks, ainda não foi validada no Codex 0.180.0 instalado. O Enxame não grava hooks globais
nem ignora essa revisão. Documentação dos contratos: [Claude Code](https://code.claude.com/docs/en/hooks)
e [Codex](https://learn.chatgpt.com/docs/hooks). Os testes não iniciam um turno real nem usam
credenciais; a chegada dos hooks de uma conversa autenticada ainda precisa de conferência
manual na versão suportada.
