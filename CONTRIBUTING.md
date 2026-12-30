# Como contribuir

Achou um problema ou tem uma ideia? [Abra uma issue](https://github.com/RenanMev/enxame/issues/new/choose). Para mudanças grandes, combine na issue antes de escrever o código.

## Código

1. Prepare o ambiente como em [Compilar](README.md#compilar).
2. Faça a mudança numa branch criada a partir da `dev`, com teste para o que mudou.
3. Rode `cargo fmt --all` e `cargo test`.
4. Abra o PR **para a `dev`**, nunca para a `main`, dizendo o que muda para quem usa. O CI roda os testes no Linux e confere o código no Windows.

O que depende do sistema fica em `src/sys/`; o resto do código não pergunta em qual sistema está. Os testes automáticos rodam no Linux. No Windows, o app é instalado e usado de verdade quando a `dev` sobe para a `main`.

## Publicar uma versão

1. Na `dev`, mude `version` no `Cargo.toml` e no `Cargo.lock` e escreva a seção dela no `CHANGELOG.md`.
2. Abra um PR da `dev` para a `main`. O CI gera os pacotes, instala e usa o app nos dois sistemas.
3. Junte com um commit de merge. A `main` cria a tag e publica a release com o texto do `CHANGELOG.md`.

Não crie a tag à mão. Se a versão já foi publicada, juntar na `main` não publica nada.

## Licença

O projeto usa a [Licença de Uso Não Comercial do Enxame](LICENSE). Leia antes de contribuir.
