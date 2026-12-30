# Pilotar o quadro

O piloto decide **o que** anda e junta os resultados. O fluxo de cada tarefa decide **como** ela é feita. Quem decide o que entra na branch principal é a pessoa.

## 1. Combine o alcance

Leia `enxame quadro` e cada tarefa livre com `enxame tarefa <n>`. Diga à pessoa, em poucas linhas: quais tarefas vai fazer, em que ordem e o fluxo de cada uma. Se ela já mandou seguir sozinho, isso é um aviso, e você continua. Tarefa sem critério de pronto: proponha um na mesma mensagem.

A sua branch é a **branch de integração**. Confira que é uma `enxame/...`; se estiver na principal, crie uma antes de mudar algo.

## 2. Distribua

Cada tarefa livre vai para um fluxo do Enxame, mesmo a pequena: ele só avança quando cada etapa termina. No editor de Fluxos, a pessoa escolhe se cada etapa abre uma conversa nova ou continua a de uma etapa anterior. Prefira continuar a conversa entre atividades dependentes, como reproduzir e corrigir, e uma conversa nova para revisão independente. A pessoa acompanha tudo na barra lateral. O seu trabalho é escolher, juntar e consertar o que a junção pedir.

```bash
enxame fluxos
enxame tarefa executar 3 --fluxo Bug
```

- Escolha o fluxo pelo tipo, em [`fluxos.md`](fluxos.md). Se a pessoa já escolheu um na tarefa, execute sem `--fluxo`.
- O ajudante parte do **seu último commit**: junte e faça commit antes de executar o que depende disso.
- Execute juntas as que não mexem nos mesmos arquivos; as outras, uma depois da outra.
- Na primeira vez a pessoa autoriza; depois, você abre até 3 ao mesmo tempo. Um fluxo que terminou não ocupa lugar.
- Para um trabalho sem tarefa no quadro, `enxame abrir --nome '<nome>' '<pedido>'` abre um agente solto. Ele ocupa um lugar até a pessoa arquivá-lo.

## 3. Acompanhe

`enxame esperar 7 8` volta quando um deles para. A saída 3 quer dizer que o prazo acabou ou que ele precisa da pessoa; a mensagem diz qual. Entre uma espera e outra, junte o que já estiver pronto.

- **Livre**: o fluxo terminou e a tarefa está em revisão. Vá para *Revise e junte*.
- **Precisa da pessoa**: só aquela tarefa para. Leia o que ele quer (`enxame ler <n>`) e continue esperando pelos outros.

Quando todos os que restam esperam a pessoa, diga a ela qual terminal e o que cada um quer, e encerre a vez. O Enxame escreve aqui assim que um fluxo terminar, e você continua daí.

## 4. Revise e junte, uma por vez

1. `enxame tarefa <n>` mostra a branch e o que cada etapa disse. Leia o diff contra a sua e confira cada critério, rodando o código.
2. `git merge <branch>` na sua branch e rode todos os testes. Conserte ali mesmo, em outro commit, o que faltar.
3. `enxame tarefa juntada <n>`. O Enxame confere no git e responde quais tarefas ficaram livres: as que dependiam desta já podem começar, sem esperar a pessoa.
4. Se a junção não tiver conserto razoável, desfaça-a, anote na tarefa o motivo com a prova e siga com as outras.

Pronto quando a branch de integração está verde e a tarefa está marcada como juntada.

## 5. Quando parar

Pare quando `enxame quadro` não tiver nenhuma livre e nenhum ajudante estiver trabalhando.

Pare também quando a pessoa pedir, ou quando tudo o que resta depende dela.

**Resumo final:** o que ficou pronto e em qual branch; decisões que você tomou e o motivo; o que travou; o que ela precisa fazer para liberar o resto (por exemplo, aceitar uma sugestão ou responder um terminal).
