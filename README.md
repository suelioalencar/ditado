# Ditado

Ditado por voz offline para Windows, com o modelo aberto [TinyASR](https://github.com/dkaraush/tinyasr) do Telegram. Você fala e o texto aparece onde está o cursor. O áudio não sai do computador.

Idiomas: português, inglês, espanhol e italiano.

## Usar no OpenLogi

**Anel de ações:** abra o anel, clique em "Ditado" e fale. O texto vai aparecendo onde está o cursor e se corrige enquanto você fala. Três segundos depois de você parar, o ditado encerra e o texto completo também fica copiado (Ctrl+V). Para terminar antes, clique na barra ou acione o anel de novo.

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
- Arraste a barra do microfone para onde quiser; ela lembra o lugar. Um clique nela encerra o ditado.
- `Esc` cancela a gravação.
- Clique com o botão direito no ícone para escolher idioma, microfone, modo de inserção e início com o Windows (desligado por padrão).

Se você clicar ou teclar durante o ditado, o Ditado para de escrever no campo, para não apagar nada seu, e o texto completo fica copiado. Para inserir só no final, desmarque "Escrever enquanto falo" em Modo de inserção.

O texto também fica na área de transferência, substituindo o que estava lá. O tempo de silêncio é o `silencio_segundos` da configuração; `0` desliga o encerramento automático.

A configuração fica em `%APPDATA%\Ditado\config.toml`.

## Compilar

```
cargo build --release
```

O resultado é um único arquivo, `target/release/ditado.exe`, com os modelos embutidos.

## Licença

Apache 2.0. Veja [NOTICE](NOTICE) para os créditos.
