# Mudanças

O formato segue o [Keep a Changelog](https://keepachangelog.com/pt-BR/1.1.0/), e as versões seguem o [SemVer](https://semver.org/lang/pt-BR/).

## [0.2.1] - 2026-12-30

### Corrigido

- No Windows, os acentos no nome das pastas e dos arquivos apareciam embaralhados no terminal.

## [0.2.0] - 2026-12-30

Primeira versão com pacotes prontos para baixar.

### Novo

- **Windows, em prévia.** Instalador que não pede administrador e uma versão em `.zip`. Precisa do [Git para Windows](https://git-scm.com/download/win), porque os terminais usam o Git Bash. Os executáveis ainda não são assinados, então o SmartScreen pode avisar na primeira vez.
- **Quadro de tarefas** por projeto, para você e os agentes.
- **Agente que pilota**: um agente pega tarefas do quadro e manda fluxos fazerem cada uma, com até 3 ajudantes ao mesmo tempo.
- **Ralph**: um agente repete a tarefa até o teste passar, com limite de tentativas e de prazo.
- **Comando `enxame`** dentro dos terminais, para um agente ver, ler e mandar pedidos a outro.
- **Verificação ligada ao código**: Alterações diz se o teste passou neste código ou se ele já mudou.
- **Preparo com aprovação**: os comandos que preparam cada cópia só rodam depois que você os confere, e uma falha não repete o que já terminou.
- **Porta própria** para o servidor de cada cópia de fluxo.
- Um clique no projeto abre um shell, sem formulário.
- Novo terminal mostra de que commit a cópia parte e o que fica de fora.
- A tela Agentes mostra o que cada agente oferece e a versão instalada.
- Uma etapa pode continuar a conversa de uma etapa anterior.

### Melhor

- Ctrl Shift J leva primeiro às perguntas, depois às falhas e por fim a quem terminou.
- Fechar o app no meio de um fluxo não perde nem repete trabalho: ao voltar, ele confere a pasta, a branch, os commits e os processos.
- O aviso de conflito separa os trechos sobrepostos dos que não se tocam.

### Mudou

- A licença agora é a [Licença de Uso Não Comercial do Enxame](LICENSE). As versões até a 0.1.2 continuam sob a licença MIT com que foram publicadas.
