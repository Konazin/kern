# Kern

Agente de código para modelos locais pequenos em PCs fracos, escrito em Rust. Lê o projeto, edita arquivos, roda testes e usa git, sempre com as permissões decididas pelo código, não pelo modelo.

Estado: em desenvolvimento, ainda sem versão pública. O núcleo, o `kern run` e a interface de terminal funcionam com modelos reais no Linux. MCP, Skills, sandbox e os apps de PC e de Android ainda não existem, e o `kern.exe` nunca foi usado num Windows de verdade.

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

## Configurar

`kern status` mostra onde fica o `config.toml`. Tudo é opcional:

```toml
max_output = 2048
thinking = false

# Desligado, o terminal volta a cuidar do mouse e a selecionar texto sem Shift.
mouse = true

# Com um modelo aqui, o Kern abre e fecha o llama-server sozinho.
[server]
model = "/caminho/modelo.gguf"
context = 8192
args = ["--device", "Vulkan0", "-ngl", "99"]
```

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

`python3 bench/bench.py --label nome` mede as 11 tarefas difíceis no modelo que estiver aberto. `--check` confere só as tarefas, sem modelo. `bench/duel.py` põe o Kern contra o Pi e o little-coder nas mesmas tarefas.
