# Fluxos por tipo de tarefa

Escolha o menor fluxo que cobre o risco. Na dúvida entre dois, o maior.

| Tipo | Quando | Etapas |
| --- | --- | --- |
| **Simples** | Um lugar só, comportamento óbvio | fazer → testar |
| **Bug** | Algo que deveria funcionar e não funciona | reproduzir → corrigir → testar → revisar |
| **Completo** | Comportamento novo, ou mais de uma parte do sistema | planejar → fazer por fatias → testar → revisar |
| **Investigar** | A resposta é uma decisão ou um diagnóstico | perguntar → procurar → responder |

## O que encerra cada etapa

- **Reproduzir**: um comando que falha por causa deste defeito. Ele vira o teste da correção.
- **Planejar**: as fatias escritas numa anotação da tarefa. Cada fatia atravessa o sistema e pode ser conferida sozinha.
- **Fazer**: a fatia funciona e está num commit.
- **Testar**: os testes do projeto passam, e cada critério da tarefa foi exercitado do jeito que a pessoa usaria.
- **Revisar**: alguém que não escreveu o código comparou o diff com os critérios. Um achado só conta com prova: um comando que falha ou a linha que contraria o critério. O que for real volta para *fazer*; na terceira volta, chame a pessoa.
- **Responder**: a conclusão numa anotação, com as fontes e o que ficou incerto.

## Quem revisa

Quem escreveu tende a aprovar o próprio trabalho. Use, nesta ordem: o piloto, quando foi um ajudante que fez; um subagente seu com contexto limpo, que recebe só a tarefa e o diff; ou outro agente pelo `enxame abrir`.

## Quem garante a ordem

Nas tarefas que você faz sozinho, a ordem depende de você segui-la. Com `enxame tarefa executar <n> --fluxo <nome>`, o app só avança quando cada etapa termina. `enxame fluxos` lista os que você pode usar; a pessoa cria outros na tela **Fluxos** e libera cada um em "Agentes podem usar".
