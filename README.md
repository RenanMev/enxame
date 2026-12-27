# Enxame

Vários agentes de código em paralelo, cada um num terminal real e no seu próprio worktree do git. Escrito em Rust com GPUI, a biblioteca de interface do editor Zed.

O Enxame abre o programa oficial de cada agente, com o login que você já fez nele. Ele não lê nem guarda credenciais.

## Licença

O Enxame é gratuito para fins não comerciais. Você pode usar, modificar e compartilhar o programa gratuitamente sob os termos da [Licença de Uso Não Comercial do Enxame](LICENSE). A licença proíbe vender o programa, cobrar pelo acesso a ele ou usá-lo para desenvolver, operar ou comercializar produtos ou serviços com finalidade comercial.

## Instalar

```sh
sudo apt install ./enxame_0.1.0_amd64.deb
```

Precisa de Linux com driver Vulkan. Os agentes são instalados à parte.

## Compilar

```sh
sudo apt install build-essential cmake pkg-config libxkbcommon-dev libxkbcommon-x11-dev \
  libwayland-dev libx11-xcb-dev libfontconfig-dev libfreetype-dev
cargo run --release
packaging/deb.sh   # gera dist/*.deb
```

## Atalhos

| Atalho | O que faz |
| --- | --- |
| Ctrl Shift N | Nova tarefa |
| Ctrl Shift J | Ir para o próximo agente que espera você |
| Ctrl Shift P | Buscar tarefa ou comando |
| Ctrl Shift D | Alterações |
| Ctrl Shift T | Novo terminal na tarefa |
| Ctrl Shift W | Fechar aba |
| Ctrl Tab | Próxima aba |
| Ctrl Shift ↑ ↓ | Trocar de tarefa |
| Ctrl Shift O | Abrir projeto |
| Ctrl Shift H | Agentes |
| Ctrl Shift B | Barra lateral |
| Ctrl Shift C / V | Copiar / colar no terminal |
| Ctrl + / − / 0 | Tamanho da letra |

Shift com o mouse seleciona texto mesmo quando o agente usa o mouse. Ctrl com clique abre links.

## Onde ficam as coisas

- `~/.local/share/enxame/enxame.db`: projetos e tarefas
- `~/.local/share/enxame/worktrees/`: as cópias de trabalho
- `~/.config/enxame/harnesses.json`: agentes que você mudou ou criou

Remover uma tarefa apaga a pasta do worktree, mas a branch `enxame/...` e os commits ficam no repositório.

## Limites conhecidos

- O estado do agente (trabalhando, precisa de você, terminou) é deduzido do que aparece no terminal, então pode errar.
- Arquivos ignorados pelo git, como `.env` e `node_modules`, não vão para o worktree.
- Trazer a branch de volta (merge ou pull request) é feito por você, no terminal da tarefa.
