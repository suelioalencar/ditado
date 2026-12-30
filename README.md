# Ditado

Ditado por voz offline para Windows, com o modelo aberto [TinyASR](https://github.com/dkaraush/tinyasr) do Telegram. Você fala e o texto aparece onde está o cursor. O áudio não sai do computador.

Idiomas: português, inglês, espanhol e italiano.

## Usar no OpenLogi

**Anel de ações:** abra o anel e clique em "Ditado" para começar; repita para parar e inserir o texto.

Para vincular, use o menu do ícone na bandeja, em OpenLogi, ou o terminal:

```
ditado openlogi listar
ditado openlogi vincular --anel TopLeft
ditado openlogi vincular --botao Forward
ditado openlogi remover
```

Em um botão do mouse, segure para falar e solte para inserir. O Ditado faz backup do `config.toml` e guarda a ação anterior para poder restaurá-la.

À mão: no OpenLogi, crie um atalho personalizado `F20` ou um comando `"C:\caminho\ditado.exe" alternar`.

## Usar no Windows

- Clique no ícone da bandeja para começar e parar.
- `Ctrl+Alt+Espaço`: toque para começar e parar, ou segure para falar.
- `Esc` cancela a gravação.
- Clique com o botão direito no ícone para escolher idioma, microfone, modo de inserção e início com o Windows (desligado por padrão).

Se a janela de destino mudar durante o ditado, o texto vai para a área de transferência.

A configuração fica em `%APPDATA%\Ditado\config.toml`.

## Compilar

```
cargo build --release
```

O resultado é um único arquivo, `target/release/ditado.exe`, com os modelos embutidos.

## Licença

Apache 2.0. Veja [NOTICE](NOTICE) para os créditos.
