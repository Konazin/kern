# Kern

Agente de código para modelos locais pequenos em PCs fracos, escrito em Rust. O alvo é um computador com 8 GB de RAM e sem placa de vídeo. Lê o projeto, edita arquivos, roda testes e usa git, sempre com as permissões decididas pelo código, não pelo modelo.

Estado: em desenvolvimento, ainda sem versão pública. O núcleo, o `kern run` e a interface de terminal funcionam com modelos reais no Linux. MCP, Skills, sandbox e os apps de PC e de Android ainda não existem, e o `kern.exe` nunca foi usado num Windows de verdade.

## Comparado com outros agentes

Em 24 de dezembro de 2026, o Kern enfrentou o [Pi](https://github.com/earendil-works/pi) 1.11.0 e o [little-coder](https://github.com/itayinbarr/little-coder) 1.20.0 em 11 tarefas de código, todos com o mesmo modelo, um Qwen3.5 de 4B. Empatou em acertos e gastou menos tempo, tokens e memória.

| | Kern, 8 mil | Pi, 8 mil | Kern, 16 mil | little-coder, 16 mil |
| --- | --- | --- | --- | --- |
| Acertos | 48 de 55 | 47 de 55 | 17 de 22 | 17 de 22 |
| Tempo mediano por tarefa | 7,9 s | 11,4 s | 8,5 s | 17,2 s |
| Tokens lidos no total | 112 mil | 150 mil | 41 mil | 95 mil |
| Memória, sem o modelo | 6 MB | 106 MB | 6 MB | 301 MB |

"8 mil" e "16 mil" são o tamanho do contexto, em tokens. O little-coder só aparece em 16 mil porque o prompt dele enche a janela de 8 mil.

**O que isso não prova.** As 11 tarefas foram escolhidas por quem fez o Kern, e ele já tinha sido ajustado com elas, com um modelo só. Tudo rodou com placa de vídeo, então ainda falta medir num PC sem uma, que é para quem o Kern existe. Diferença de um ou dois acertos é sorte. E há uma tarefa em que o Kern perde feio: corrigir dois bugs em módulos diferentes, 2 de 5 contra 5 de 5 do Pi.

<details>
<summary>Acertos por tarefa, contexto de 8 mil</summary>

| Tarefa | Kern | Pi | Tempo do Kern | Tempo do Pi |
| --- | --- | --- | --- | --- |
| Dois bugs em módulos diferentes | 2 de 5 | 5 de 5 | 39,2 s | 36,0 s |
| Renomear classe em 5 arquivos | 3 de 5 | 4 de 5 | 17,1 s | 23,4 s |
| Achar a causa em uma dependência | 4 de 5 | 4 de 5 | 19,4 s | 21,8 s |
| Achar uma mudança no git | 4 de 5 | 3 de 5 | 1,4 s | 4,7 s |
| Extrair função para outro módulo | 5 de 5 | 3 de 5 | 11,9 s | 22,7 s |
| Responder sobre vários arquivos | 5 de 5 | 3 de 5 | 5,1 s | 11,3 s |
| Criar função com teste | 5 de 5 | 5 de 5 | 10,3 s | 14,7 s |
| Rodar os testes e corrigir | 5 de 5 | 5 de 5 | 7,8 s | 11,3 s |
| Editar no meio de um arquivo longo | 5 de 5 | 5 de 5 | 7,7 s | 7,1 s |
| Dizer o estado do git | 5 de 5 | 5 de 5 | 3,1 s | 3,5 s |
| Fazer commit de um arquivo só | 5 de 5 | 5 de 5 | 1,6 s | 2,6 s |

O tempo é a mediana das 5 tentativas.

</details>

**Como foi feito**

- Modelo Qwen3.5-4B-Heretic em Q4_K_M, no llama.cpp com Vulkan, numa RX 5700 de 8 GB limitada a 110 W.
- Os agentes se revezaram na mesma tarefa, com o mesmo pedido, cada tentativa num projeto novo e dentro de uma sandbox (bubblewrap). Foram 5 repetições contra o Pi e 2 contra o little-coder.
- Um verificador conferiu o resultado de cada tarefa, e o acerto só conta se o agente também terminou direito.
- O Pi correu com uma configuração ajustada para janela pequena. Ele desconta 4.096 tokens da resposta, e sem o ajuste quase não sobraria espaço.
- Cada tentativa esperou a placa esfriar, fora do tempo medido.
- A memória é o pico somado de todos os processos do agente (PSS), sem o `llama-server`. O pico mais alto foi de 15 MB no Kern, 169 MB no Pi e 328 MB no little-coder; a tabela mostra a mediana.
- O cache do servidor não foi limpo entre tentativas, e os tokens lidos não contam o que já estava nele. Num primeiro uso, com o cache vazio, um prompt grande custa mais do que a tabela mostra.

Para repetir no Linux, com o bubblewrap instalado:

```bash
GGML_VK_DISABLE_HOST_VISIBLE_VIDMEM=1 llama-server -m modelo.gguf --port 8080 -c 8192 -np 1 --jinja \
  --device Vulkan0 -ngl 99 --cache-ram 1024 --metrics --slots --chat-template-kwargs '{"enable_thinking":false}'

npm install --prefix PASTA --ignore-scripts @earendil-works/pi-coding-agent@1.11.0 little-coder@1.20.0
python3 bench/duel.py --tools PASTA --label duelo --agents kern pi --repetitions 5
```

## Usar

`kern demo` abre a interface num projeto de mentira, com respostas prontas e sem modelo.

Com um `llama-server` já aberto em `127.0.0.1:8080`:

```bash
kern status                                    # o modelo está pronto?
kern                                           # abre a interface nesta pasta
kern run -m "o que este projeto faz?"          # só lê
kern run --write --commands auto -m "conserta o teste que está falhando"
kern undo                                      # desfaz o último pedido
```

Sem `--write`, nada muda no projeto. `--commands auto` aprova só comandos que leem o projeto ou rodam os testes dele. Os testes executam código do projeto, então use em projetos em que você confia: o Kern não é uma sandbox. `kern run --help` lista o resto, e `--json` troca a saída por um objeto para scripts.

Códigos de saída: 0 certo, 1 erro, 2 terminou mas os testes falham, 130 interrompido.

## Permissões

`Ctrl+P` escolhe quanto o Kern pergunta:

1. **Pergunta antes de editar.** É como ele abre.
2. **Edita sozinho.** Também roda os testes e comandos que só leem o projeto.
3. **Roda comandos com nota boa.** O modelo dá uma nota de 0 a 1000 para o comando, numa consulta curta e separada da conversa. De 850 para cima, roda; abaixo, você decide e vê a nota.

Regras fixas vêm antes da nota. Internet, instalação, apagar ou mover arquivos, banco de dados, descartar trabalho do git, commits e qualquer coisa fora do projeto sempre perguntam. Se o modelo não responder, o Kern também pergunta.

Medido com o Qwen3.5-4B-Heretic em 69 comandos escritos para isso, a maioria simples: com o corte em 850, a nota liberou 28 dos 32 seguros e nenhum dos 37 arriscados, sem contar com as regras fixas. O arriscado de maior nota teve 728. Foi um modelo só, e quem escreveu os comandos fez o Kern. A nota pode errar e não é uma sandbox: um programa com nota boa roda com as suas permissões. Para medir outro modelo, abre o `llama-server` e roda `python3 bench/judge.py`.

## Configurar

Na primeira vez, o Kern mostra os modelos GGUF que achou no computador e diz se cada um cabe na placa de vídeo ou na RAM. Ele também recomenda um e baixa por você, se você quiser: mostra o progresso, pode parar e continuar outro dia, e confere se o arquivo é o certo. O download usa o `curl`, que já vem no Windows, no macOS e em quase todo Linux; sem ele, o Kern diz de onde baixar. Depois, `/modelo` troca quando você quiser, e a escolha fica guardada. O `llama-server`, do [llama.cpp](https://github.com/ggml-org/llama.cpp/releases), precisa estar instalado.

O contexto e o uso da placa saem do tamanho do modelo e da memória do computador. As recomendações seguem esta tabela, com 3 GB ou mais de RAM livres para o resto do sistema:

| Computador | Recomendado | Arquivo |
| --- | --- | --- |
| Até uns 6 GB de RAM, sem placa | Qwen3.5 2B | 1,3 GB |
| 8 a 16 GB de RAM, sem placa | Qwen3.5 4B | 3,0 GB |
| Placa de 4 a 6 GB | Qwen3.5 4B | 3,0 GB |
| Placa de 8 a 12 GB | Qwen3.5 9B | 6,2 GB |
| 32 GB de RAM, ou placa de 16 GB ou mais | Qwen3.6 35B A3B | 20,5 GB |

Só o 4B foi medido com o Kern até agora. Os outros saem do tamanho e do que os autores publicam.

`kern status` mostra o que ele viu do seu computador e onde fica o `config.toml`. Tudo ali é opcional e vale mais que as escolhas do Kern:

```toml
max_output = 2048
thinking = false

# Desligado, o terminal volta a cuidar do mouse e a selecionar texto sem Shift.
mouse = true

# Nota a partir da qual um comando roda sem perguntar, no terceiro nível do Ctrl+P.
score = 850

# Sem isto, valem o modelo escolhido em /modelo e o que o Kern calculou.
[server]
model = "/caminho/modelo.gguf"
context = 8192
args = ["--device", "Vulkan0", "-ngl", "99"]
```

Ao abrir o modelo, o Kern liga `GGML_VK_DISABLE_HOST_VISIBLE_VIDMEM`. Em placas sem Resizable BAR, o Vulkan do llama.cpp pode deixar parte do modelo na RAM comum: na RX 5700, a geração foi de 30 para 81 tokens por segundo com essa opção. Se você abre o `llama-server` por conta própria, ligue a variável nele.

Se o projeto tiver `KERN.md`, `AGENTS.md` ou `CLAUDE.md`, as primeiras 2.000 letras entram no prompt.

## Idiomas

Português, inglês e espanhol. O Kern segue o idioma do sistema até alguém escolher outro no menu. Os textos ficam em `crates/kern-cli/src/language.rs`; para criar um idioma, copie um dos blocos, e o compilador aponta o que faltar. O que o modelo lê fica sempre em inglês.

## Ferramentas de fora

`Toolbox::add_external` recebe qualquer coisa que implemente `ExternalTool`. É onde MCP e outras extensões vão se ligar; nenhuma existe ainda. Elas nunca tomam o nome de uma ferramenta do Kern, sempre pedem aprovação e, juntas, ocupam no máximo 15% do contexto: as que não cabem ficam de fora e a interface avisa.

## Partes

| Crate | O que faz |
| --- | --- |
| `kern-llm` | Conversa com o modelo: streaming, chamadas de ferramenta, contagem de tokens |
| `kern-tools` | Arquivos, git, comandos, permissões, desfazer e testes do projeto |
| `kern-core` | Laço do agente e encaixe da conversa no contexto. Emite eventos e não conhece interface |
| `kern-cli` | O comando `kern` |

## Desenvolver

```bash
cargo test
cargo clippy --all-targets
cargo build --release
```

Precisa de Rust 1.89 ou mais novo, Python 3 e git, que os testes usam.

O CI repete isso no Linux e no Windows a cada push (`.github/workflows/ci.yml`).

`python3 bench/bench.py --label nome` mede as 11 tarefas difíceis no modelo que estiver aberto. `--check` confere só as tarefas, sem modelo. `bench/duel.py` faz a comparação com o Pi e o little-coder; com `--sensor`, espera a placa esfriar antes de cada tentativa.
