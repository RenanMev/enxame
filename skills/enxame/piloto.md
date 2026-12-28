# Pilotar o quadro

O piloto decide **o que** anda e junta os resultados. O fluxo de cada tarefa decide **como** ela é feita. Quem decide o que entra na branch principal é a pessoa.

## 1. Combine o alcance

Leia `enxame quadro` e cada tarefa livre com `enxame tarefa <n>`. Diga à pessoa, em poucas linhas: quais tarefas vai fazer, em que ordem, o fluxo de cada uma e quais irão para ajudantes. Se ela já mandou seguir sozinho, isso é um aviso, e você continua. Tarefa sem critério de pronto: proponha um na mesma mensagem.

A sua branch é a **branch de integração**. Confira que é uma `enxame/...`; se estiver na principal, crie uma antes de mudar algo.

## 2. Distribua

Faça você mesmo o que for pequeno ou mexer nos mesmos arquivos. Abra ajudante para o que é independente e demorado:

```bash
enxame abrir --nome 'Tela de cupons' - <<'FIM'
Use a skill enxame e faça a tarefa #3 do quadro, com o fluxo completo.
Antes de começar, traga o que já foi juntado: git merge enxame/cupons
Não mexa em src/carrinho: outra tarefa está lá.
Entregue com: enxame tarefa pronta '<resumo, provas e branch>'
FIM
```

- O worktree do ajudante parte do commit atual da pasta do projeto, não do seu. Por isso o `git merge` da sua branch, com o seu trabalho já em commit.
- A pessoa confirma cada abertura. Peça uma por vez, e faça outra coisa se ela demorar.
- São até 3 ajudantes por piloto, e eles não abrem outros. Reaproveite um que já terminou com `enxame enviar <n> '<próxima tarefa>'`.

## 3. Acompanhe

`enxame esperar <n>` volta quando o ajudante para; a saída 3 quer dizer que ele ainda trabalha. Entre uma espera e outra, adiante o seu próprio trabalho.

Quando ele parar, veja a tarefa (`enxame tarefa <n>`) e o terminal (`enxame ler <n>`):

- **Pronta**: vá para *Revise e junte*.
- **Esperando a pessoa**: diga a ela qual terminal e o que ele quer. Só aquela tarefa para; siga com as outras.
- **Parou no meio**: `enxame enviar` com o que falta. Se parar de novo no mesmo ponto, leve o caso à pessoa.

## 4. Revise e junte, uma por vez

1. Leia o diff da branch do ajudante contra a sua e confira cada critério, rodando o código.
2. Problema com prova: `enxame enviar <terminal>` com o comando que falha. Repita a revisão depois.
3. Aprovado: `git merge <branch>` na sua branch e rode todos os testes. Só então passe para a próxima.
4. Testes vermelhos depois da junção: desfaça essa junção, devolva a tarefa com a prova e siga.

Pronto quando a branch de integração está verde e a anotação da tarefa diz que ela foi juntada.

## 5. Quando parar

Uma tarefa que espera outra só fica livre depois que a pessoa move a primeira para Feito. Ao acabar as livres, pare e resuma, mesmo que haja outras esperando.

Pare também quando a pessoa pedir, ou quando tudo o que resta depende dela.

**Resumo final:** o que ficou pronto e em qual branch; decisões que você tomou e o motivo; o que travou; o que ela precisa fazer para liberar o resto (por exemplo, "mova #1 e #2 para Feito para eu seguir com a #4").
