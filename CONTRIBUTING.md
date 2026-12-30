# Como contribuir

Achou um problema ou tem uma ideia? [Abra uma issue](https://github.com/RenanMev/enxame/issues/new/choose). Para mudanças grandes, combine na issue antes de escrever o código.

## Código

1. Prepare o ambiente como em [Compilar](README.md#compilar).
2. Faça a mudança numa branch, com teste para o que mudou.
3. Rode `cargo fmt --all` e `cargo test`.
4. Abra o PR dizendo o que muda para quem usa. O CI gera e instala os pacotes de Linux e Windows.

O que depende do sistema fica em `src/sys/`; o resto do código não pergunta em qual sistema está. Os testes automáticos rodam no Linux; no Windows, o CI instala o pacote e usa o app de verdade.

## Publicar uma versão

1. Mude `version` no `Cargo.toml` e escreva a seção dela no `CHANGELOG.md`.
2. Com o CI da `main` verde, crie a tag: `git tag v0.2.0 && git push origin v0.2.0`.

A tag gera os pacotes, as somas de verificação e a release, com o texto do `CHANGELOG.md`.

## Licença

O projeto usa a [Licença de Uso Não Comercial do Enxame](LICENSE). Leia antes de contribuir.
