# De um objetivo para tarefas

1. **Entenda.** Leia o código que o objetivo toca. Pergunte à pessoa só o que muda o plano e o código não responde.
2. **Fatie.** Cada tarefa atravessa o sistema (dado, regra, tela, teste), pode ser conferida sozinha e cabe numa conversa. A exceção é a mudança mecânica em muitos lugares: primeiro o novo ao lado do antigo, depois a migração em lotes, por fim a remoção do antigo.
3. **Ligue.** Marque como dependência só o que de fato impede o começo. Quanto menos dependências, mais tarefas andam juntas.
4. **Mostre antes de gravar**: número, título, tipo, critérios e de quem depende. Ajuste até a pessoa aprovar.
5. **Grave** uma por vez, na ordem das dependências:

```bash
enxame tarefa criar - <<'FIM'
Calcular o desconto no carrinho
Tipo: completo
Depende de: Guardar os cupons no banco

Pronta quando:
- cupom vencido não desconta
- o total nunca fica negativo
FIM
```

A primeira linha é o título. As tarefas entram como **sugestão**: a pessoa aceita cada uma no quadro. O campo "Depende de" do quadro também é ela quem preenche; diga quais números ligar. O quadro guarda até 20 sugestões pendentes.

Pronto quando toda parte do objetivo está em alguma tarefa e a pessoa sabe o que aceitar e o que ligar.
