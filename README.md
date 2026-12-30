# Ditado

Ditado por voz offline para Windows, com o modelo aberto [TinyASR](https://github.com/dkaraush/tinyasr) do Telegram. Você fala e o texto aparece onde está o cursor. O áudio não sai do computador.

Idiomas: português, inglês, espanhol e italiano.

## Baixar

Baixe o `ditado.exe` na [página de versões](https://github.com/suelioalencar/ditado/releases/latest) e abra. Não precisa instalar nem ter internet. O programa não tem assinatura digital, então o Windows pode mostrar um aviso: clique em "Mais informações" e depois em "Executar assim mesmo".

Na janela que abre, marque como quer ditar: atalho de teclado, ícone na bandeja do sistema ou mouse Logitech com OpenLogi. Dá para usar os três ao mesmo tempo. Ali também ficam idioma, microfone, início com o Windows e um campo para experimentar.

Fechar a janela não encerra o Ditado. Para voltar a ela, abra o programa de novo.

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
- `Ctrl+Alt+Espaço` (dá para trocar): toque para começar e parar, ou segure para falar.
- Arraste a barra do microfone para onde quiser; ela lembra o lugar. Um clique nela encerra o ditado.
- `Esc` cancela a gravação.
- Atalho "Ditar" na área de trabalho, criado na janela: dois cliques começam, e de novo encerram.

Se você clicar ou teclar durante o ditado, o Ditado para de escrever no campo, para não apagar nada seu, e o texto completo fica copiado. Para inserir só no final, desmarque "Escrever enquanto falo" em Modo de inserção.

O texto também fica na área de transferência, substituindo o que estava lá. O tempo de silêncio é o `silencio_segundos` da configuração; `0` desliga o encerramento automático.

A configuração fica em `%APPDATA%\Ditado\config.toml`.

## Palavras que você mais usa

Na janela, liste nomes e termos que o modelo costuma errar, separados por vírgula: `QGBT, eletroduto`. Ele passa a preferir essas palavras (até 64). Quando ele sempre escreve de um mesmo jeito errado, use a troca: `coordena uei = CoordenaWay`.

## Compilar

```
cargo build --release
```

O resultado é um único arquivo, `target/release/ditado.exe`, com os modelos embutidos.

## Licença

Apache 2.0. Veja [NOTICE](NOTICE) para os créditos.
