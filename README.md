# Kern

Agente de código para modelos locais pequenos em PCs fracos, escrito em Rust. O alvo é um computador com 8 GB de RAM e sem placa de vídeo. Lê o projeto, edita arquivos, roda testes e usa git, sempre com as permissões decididas pelo código, não pelo modelo.

- **Leve.** Um arquivo de 6 MB, sem Node nem Python. Usou 6 MB de RAM nos testes, sem contar o modelo.
- **Prompt curto.** Instruções e ferramentas somam uns 800 tokens. Skills e MCP só gastam prompt quando ligados, e mesmo assim entram só os nomes.
- **Preso ao projeto.** No Linux, os comandos aprovados rodam numa sandbox: só mudam o projeto, não veem suas senhas e ficam sem internet até você deixar.
- **Tudo no seu computador.** O Kern conversa com o `llama-server` da sua máquina, ou com o servidor de modelos que você escolher. Só usa a internet quando você pede para baixar um modelo ou atualizar.

Funciona com modelos reais no Linux. No Windows, passa nos testes automáticos, mas ninguém usou no dia a dia ainda, e lá não há sandbox.

## Instalar

Linux:

```bash
curl -fsSL https://raw.githubusercontent.com/Konazin/kern/main/install.sh | sh
```

Windows, no PowerShell:

```powershell
irm https://raw.githubusercontent.com/Konazin/kern/main/install.ps1 | iex
```

Os dois baixam a versão mais nova, conferem o SHA-256 e instalam só para o seu usuário. Depois, `kern update` atualiza. O Kern nunca procura versões por conta própria.

Você também precisa do `llama-server`, do [llama.cpp](https://github.com/ggml-org/llama.cpp/releases), e, no Linux, do pacote `bubblewrap` para a sandbox. O modelo o Kern baixa por você.

## Comparado com outros agentes

Em 24 de dezembro de 2026, o Kern enfrentou o [Pi](https://github.com/earendil-works/pi) 1.11.0 e o [little-coder](https://github.com/itayinbarr/little-coder) 1.20.0 em 11 tarefas de código, todos com o mesmo modelo, um Qwen3.5 de 4B. Empatou em acertos e gastou menos tempo, tokens e memória.

| | Kern, 8 mil | Pi, 8 mil | Kern, 16 mil | little-coder, 16 mil |
| --- | --- | --- | --- | --- |
| Acertos | 48 de 55 | 47 de 55 | 17 de 22 | 17 de 22 |
| Tempo mediano por tarefa | 7,9 s | 11,4 s | 8,5 s | 17,2 s |
| Tokens lidos no total | 112 mil | 150 mil | 41 mil | 95 mil |
| Memória, sem o modelo | 6 MB | 106 MB | 6 MB | 301 MB |

"8 mil" e "16 mil" são o tamanho do contexto, em tokens. O little-coder só aparece em 16 mil porque o prompt dele enche a janela de 8 mil.

**O que isso não prova.** As 11 tarefas foram escolhidas por quem fez o Kern, e ele já tinha sido ajustado com elas, com um modelo só. Tudo rodou com placa de vídeo. Diferença de um ou dois acertos é sorte. E há uma tarefa em que o Kern perde feio: corrigir dois bugs em módulos diferentes, 2 de 5 contra 5 de 5 do Pi.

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

## Sem placa de vídeo

As mesmas 11 tarefas, só com processador: 4 núcleos virtuais de um Xeon de 2,1 GHz, com o `llama-server` preso em 5 GB de RAM, que é o que sobra para ele num PC de 8 GB. Contexto de 8 mil tokens.

| | Qwen3.5 4B | 4B com MCP ligado | Qwen3.5 2B |
| --- | --- | --- | --- |
| Acertos | 19 de 22 | 9 de 11 | 3 de 11 |
| Tempo mediano por tarefa | 1 min 40 s | 1 min 19 s | 2 min 14 s |
| Leitura do prompt | 55 tokens/s | | 169 tokens/s |
| Geração | 6 tokens/s | | 12 tokens/s |
| RAM que o servidor não devolve | 3,6 GB | | 1,8 GB |

O 4B dá conta, sem pressa: um commit leva 20 segundos, corrigir dois bugs em módulos diferentes leva 4 minutos. O 2B só acertou perguntas sobre o git e uma edição pequena; nas outras, ficou dando voltas. A coluna do MCP usa três servidores com mais de 100 ferramentas no total, que as tarefas não precisavam: eles não derrubaram os acertos nem o tempo.

Aqui só o Kern foi medido, sem os rivais, e num servidor virtual: um PC de verdade, com outra memória e um navegador aberto, pode ser mais lento. Com uma ou duas tentativas por tarefa, os acertos dão uma ideia, não uma taxa. Uma das duas rodadas do 4B foi antes do último ajuste no Kern.

Sem limite, o `llama-server` chegou a 11 GB de RAM em 13 minutos com o 4B, porque guarda cópias da conversa para não reler. O Kern põe um teto nessas cópias. Se você abre o servidor por conta própria num PC fraco, use `--cache-ram 0 --ctx-checkpoints 8 --checkpoint-min-step 256`.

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

Sem `--write`, nada muda no projeto. `--commands auto` aprova só comandos que leem o projeto ou rodam os testes dele; com `--write` e a sandbox, também o código do projeto e `python -c`. `--allow-command` e `--allow-tool` aprovam um comando ou uma ferramenta de MCP pelo nome. `kern run --help` lista o resto, e `--json` troca a saída por um objeto para scripts.

Na interface, `/` mostra os comandos, `Ctrl+R` abre outro projeto numa aba e `/reabrir` traz de volta as abas da última vez, cada uma com a sua conversa.

Enquanto o modelo trabalha, dá para ler o que ele pensa e cada linha que ele escreve ou edita, antes de o arquivo mudar. Uma linha diz o que está acontecendo, há quanto tempo e a quantos tokens por segundo. Com o `llama-server`, mostra também quanto do pedido o modelo já leu, em porcentagem.

Arraste o mouse para selecionar: o texto vai para a área de transferência quando você solta, sem as quebras que a tela fez. Dois cliques pegam a palavra. Por SSH, a cópia depende de o terminal aceitar OSC 52.

Uma mensagem que começa com `!` roda o comando no seu terminal, sem passar pelo modelo e fora da sandbox: `!git log`. A saída aparece na conversa e vai junto no próximo pedido. Vários rodam ao mesmo tempo, então um servidor pode ficar aberto (`!npm run dev`); `Esc` para o último, e fechar o Kern para todos. Também funciona com uma pergunta do Kern aberta.

`/personalidade` escolhe o jeito do modelo falar (padrão, direto, colega ou professor) e quanto você sabe de programação, e aceita um texto seu, de até 600 letras. Só o que você escolher entra no prompt, no fim dele, em umas 40 a 80 palavras mais o seu texto. Seja qual for o jeito, ele continua avisando o que falhou, o que não testou e o que é arriscado. Vale para todas as abas, a partir do próximo pedido.

`/pensar` escolhe quanto o modelo pensa antes de agir: desligado, pouco, médio ou muito. O Kern lê do próprio modelo se ele aceita isso. O pensamento volta para o modelo enquanto ele faz a mesma tarefa e sai do contexto quando falta espaço.

Quando uma resposta bate no limite de tokens no meio de um arquivo novo, o Kern guarda a parte que chegou e o modelo continua dali.

Depois de editar, o Kern roda os testes do projeto e devolve as falhas ao modelo. Se o projeto não tem testes, ele compila. Vale também para projetos em subpastas, como `backend/pom.xml`: ele escolhe o que foi editado. Reconhece Cargo, Go, Maven, Gradle, npm e Python. Se o modelo acabou de rodar os mesmos testes e nada mudou, ele usa esse resultado em vez de rodar de novo. Quando uma edição apaga ou renomeia uma função, ele mostra ao modelo onde o projeto ainda usa o nome antigo.

Códigos de saída: 0 certo, 1 erro, 2 terminou mas os testes falham, 130 interrompido.

## Janela

O mesmo Kern em uma janela, para Linux e Windows. Ainda não faz parte da instalação; por enquanto, compila daqui, com Rust 1.95 ou mais novo:

```bash
cd gui
cargo run --release -- demo     # respostas prontas, sem modelo, num projeto de mentira
cargo run --release -- PASTA    # um projeto seu; sem a pasta, abre o último usado
```

Ela tem uma abertura animada de seis segundos, com ou sem som, que vem desligada: liga na configuração. É desenhada na hora, com as cores escolhidas, e qualquer tecla ou clique pula. O som usa o `pw-play`, o `paplay` ou o `aplay` do sistema; sem nenhum deles, ela toca muda.

`Ctrl+J` abre um terminal dentro da janela, um por projeto, na pasta dele. É o seu shell, com a sua conta e fora da sandbox. Ele só liga quando você abre, e escondê-lo não para o que está rodando. `Ctrl+Shift+C` e `Ctrl+Shift+V` copiam e colam; com texto selecionado, um botão manda o trecho para a mensagem; e, quando aparece um endereço local, como `localhost:5173`, outro botão abre no navegador.

O painel ao lado da conversa lista todos os arquivos que a tarefa mudou, e um clique mostra as mudanças de cada um. Quando uma mudança tem vários trechos, dá para recusar só alguns antes de aplicar, e o modelo fica sabendo quais. Clicar numa linha começa um comentário sobre ela; vários vão na mesma mensagem.

São cinco cores, na configuração: Rosa, Eclipse, Netuno, Aurora e Nebulosa. A cor muda a janela inteira, dos fundos aos botões.

A janela é desenhada só pelo processador e usa de 32 a 44 MB de RAM, sem contar o modelo. Parada na conversa, gasta de 1% a 2% de um núcleo. Numa conversa de 60 perguntas, gasta 3% enquanto o modelo pensa e 8% enquanto ele escreve. Na tela inicial, com o buraco negro girando a 60 quadros por segundo, são 13% em 1280x800 e 27% em 1920x1080; ele para quando você vai para outra janela e pode ser desligado na configuração. Medido no Linux, em um Xeon de 2,1 GHz.

[![Made with Slint](https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-light.svg)](https://slint.dev)

## Permissões

`Ctrl+P` escolhe quanto o Kern pergunta:

1. **Pergunta antes de editar.** É como ele abre.
2. **Edita sozinho.** Também roda os testes e comandos que só leem o projeto.
3. **Roda comandos com nota boa.** O modelo dá uma nota de 0 a 1000 para o comando, numa consulta curta e separada da conversa. De 850 para cima, roda; abaixo, você decide e vê a nota. Só existe com a sandbox ligada, então não aparece no Windows.

Regras fixas vêm antes da nota. Internet, instalação, apagar ou mover arquivos, banco de dados, descartar trabalho do git, commits e qualquer coisa fora do projeto sempre perguntam. Se o modelo não responder, ou se o arquivo que o comando roda passar de 2.000 letras, o Kern também pergunta: o modelo não veria o resto.

Medido com o Qwen3.5-4B-Heretic em 69 comandos escritos para isso, a maioria simples: com o corte em 850, a nota liberou 28 dos 32 seguros e nenhum dos 37 arriscados, sem contar com as regras fixas. O arriscado de maior nota teve 728. Foi um modelo só, e quem escreveu os comandos fez o Kern. A nota pode errar, e quem limita o estrago é a sandbox. Para medir outro modelo, abre o `llama-server` e roda `python3 bench/judge.py`.

## Sandbox

No Linux, com o [bubblewrap](https://github.com/containers/bubblewrap) instalado, cada comando aprovado e os testes do projeto rodam num espaço onde:

- só dá para escrever no projeto e numa pasta temporária;
- a sua pasta pessoal é outra, vazia. Aparecem dela só as linguagens instaladas (`~/.cargo/bin`, `~/.nvm`, o que está no `PATH`), sem chaves nem senhas;
- não há internet. Se o comando falhar por isso, o Kern pergunta se pode rodar de novo com ela. `/internet` libera de vez para os comandos do modelo;
- os hooks e a configuração do git ficam como estão, porque rodariam depois, do lado de fora;
- os serviços da sua sessão, como o Docker e o D-Bus, não aparecem.

O que precisa das suas contas ou do sistema roda fora, e o Kern avisa antes de você aprovar: `git push` e `pull`, `gh`, `ssh`, `docker`, `systemctl` e parecidos. Commits também rodam fora, com os hooks do projeto.

O que ela não faz: esconder arquivos de fora da sua pasta pessoal, que continuam visíveis para leitura; limitar RAM ou processador; proteger contra uma falha do kernel do Linux. Os servidores MCP também rodam fora dela, porque é você quem instala. `kern status` diz se a sandbox está ligada.

## Skills

Uma [skill](https://agentskills.io) é uma pasta com um `SKILL.md` que ensina uma tarefa. O Kern procura em:

1. `.kern/skills`, `.agents/skills` e `.claude/skills` do projeto;
2. `~/.config/kern/skills`;
3. `~/.agents/skills`, que outros agentes também usam. Essas começam desligadas, para não gastar o contexto de um modelo pequeno sem você saber.

`/extras` liga e desliga cada uma. O modelo vê o nome e a primeira frase da descrição; as instruções só entram quando ele pede, no fim da conversa, para não reler tudo num PC fraco.

## MCP

Servidores [MCP](https://modelcontextprotocol.io) que rodam no seu computador entram no `config.toml`:

```toml
[mcp.arquivos]
command = "npx"
args = ["-y", "@modelcontextprotocol/server-filesystem", "/caminho"]

[mcp.github]
command = "github-mcp-server"
args = ["stdio"]
env = { GITHUB_PERSONAL_ACCESS_TOKEN = "$MEU_TOKEN" }  # $ copia uma variável do seu terminal
tools = ["list_issues", "get_issue"]                   # opcional: só estas
```

O modelo recebe duas ferramentas pequenas, uma para ler como um extra funciona e outra para usar. A lista de nomes ocupa no máximo uns 10% do contexto; se não couber, cada servidor vira uma linha. O servidor abre na primeira vez para mostrar o que tem, depois só quando for usado, e fecha após 5 minutos parado. Toda chamada pede a sua aprovação.

O Kern fala a versão 2026-07-28 do protocolo e as anteriores desde 2024-11-05. Foi testado com os servidores oficiais em Node e com o SDK oficial de Python. Servidores remotos, por endereço, só com uma ponte como o `mcp-remote`.

## Configurar

Na primeira vez, o Kern mostra os modelos GGUF que achou no computador e diz se cada um cabe na placa de vídeo ou na RAM. Ele também recomenda um e baixa por você, se você quiser: mostra o progresso, pode parar e continuar outro dia, e confere se o arquivo é o certo. O download usa o `curl`, que já vem no Windows, no macOS e em quase todo Linux; sem ele, o Kern diz de onde baixar. Depois, `/modelo` troca quando você quiser, e a escolha fica guardada. O `llama-server`, do [llama.cpp](https://github.com/ggml-org/llama.cpp/releases), precisa estar instalado. Se houver mais de um no computador, como o que o Unsloth traz, o Kern usa o mais novo; `kern status` mostra qual.

Para usar um modelo que já está aberto em outro programa ou em outro computador, `/modelo` tem uma segunda aba, **Endpoint**. Escreve o endereço, como `127.0.0.1:8080`, e o Kern pede a lista em `/v1/models` e mostra os modelos com o endereço do lado. Serve para `llama-server`, Ollama, LM Studio, Unsloth Studio e outros com a mesma interface da OpenAI. Se o servidor pedir uma chave, escreve depois do endereço, com um espaço no meio; ela fica no arquivo `endpoints` da pasta de dados do Kern, que no Linux e no macOS só o seu usuário lê. Só funciona com `http`: a chave e a conversa vão sem criptografia, então usa só na sua máquina ou numa rede de confiança. Nesses modelos, quem escolhe o contexto é o servidor.

O contexto e o uso da placa saem do tamanho do modelo e da memória do computador. `/contexto` mostra os tamanhos que o modelo aceita, diz onde cada um cabe e guarda a sua escolha para aquele modelo; também dá para escrever um número. Quando o contexto não cabe inteiro na placa, o Kern o guarda em 8 bits em vez de 16, o que usa metade da memória. O que ainda passar da placa vai para a RAM e deixa tudo mais lento. As recomendações seguem esta tabela, com 3 GB ou mais de RAM livres para o resto do sistema:

| Computador | Recomendado | Arquivo |
| --- | --- | --- |
| Até uns 6 GB de RAM, sem placa | Qwen3.5 2B | 1,3 GB |
| 8 a 16 GB de RAM, sem placa | Qwen3.5 4B | 3,0 GB |
| Placa de 4 a 6 GB | Qwen3.5 4B | 3,0 GB |
| Placa de 8 a 12 GB | Qwen3.5 9B | 6,2 GB |
| 32 GB de RAM, ou placa de 16 GB ou mais | Qwen3.6 35B A3B | 20,5 GB |

Com o Kern foram medidos o 4B e o 2B. O 2B é o que cabe em 6 GB, mas só serve para perguntas e edições simples. Os outros saem do tamanho e do que os autores publicam.

`kern status` mostra o que ele viu do seu computador e onde fica o `config.toml`. Tudo ali é opcional e vale mais que as escolhas do Kern:

```toml
# O maior tamanho de uma resposta, em tokens. Ela também para onde o contexto acaba.
max_output = 8192

# Quanto o modelo pensa: "off", "low", "medium" ou "high". É o que /pensar guarda.
thinking = "off"

# Para depois de 40 passos sem mudar nenhum arquivo, ou de 400 no total. É o que /limite liga e desliga.
step_limit = true

# Internet para os comandos do modelo sem perguntar. É o que /internet liga e desliga.
internet = false

# Desligado, quem cuida do mouse e da seleção é o terminal.
mouse = true

# Nota a partir da qual um comando roda sem perguntar, no terceiro nível do Ctrl+P.
score = 850

# Comandos presos ao projeto, e outras pastas que eles podem ler.
sandbox = true
sandbox_folders = ["/dados/exemplos"]

# Sem isto, valem o modelo escolhido em /modelo e o que o Kern calculou.
[server]
model = "/caminho/modelo.gguf"
context = 8192
args = ["--device", "Vulkan0", "-ngl", "99"]
```

Mantenha o `llama-server` em dia. Em uma RX 5700 de 8 GB, o GPT OSS 20B, que não cabe inteiro na placa, foi de 6 para 24 tokens por segundo só com a troca de uma versão de outubro (build 11681) pela de dezembro (13656). Para fixar um programa, escreva `binary = "/caminho/llama-server"` em `[server]`.

Em placas sem Resizable BAR, o Vulkan do llama.cpp pode deixar parte do modelo na RAM comum: na RX 5700, a geração foi de 30 para 81 tokens por segundo com `GGML_VK_DISABLE_HOST_VISIBLE_VIDMEM`. O Kern liga essa variável quando a placa precisa ou quando não dá para saber. Se você abre o `llama-server` por conta própria, ligue nele.

Se o projeto tiver `KERN.md`, `AGENTS.md` ou `CLAUDE.md`, as primeiras 2.000 letras entram no prompt.

## Idiomas

Português, inglês e espanhol. O Kern segue o idioma do sistema até alguém escolher outro no menu. Os textos ficam em `crates/kern-cli/src/language.rs`; para criar um idioma, copie um dos blocos, e o compilador aponta o que faltar. O que o modelo lê fica sempre em inglês.

## Partes

| Crate | O que faz |
| --- | --- |
| `kern-llm` | Conversa com o modelo: streaming, chamadas de ferramenta, contagem de tokens |
| `kern-tools` | Arquivos, git, comandos, permissões, sandbox, Skills, MCP, desfazer e testes do projeto |
| `kern-core` | Laço do agente e encaixe da conversa no contexto. Emite eventos e não conhece interface |
| `kern-cli` | O comando `kern` |
| `gui` | O Kern em janela, com o mesmo cérebro do comando. Fica fora do workspace: quem só quer o terminal não compila a janela |

## Desenvolver

```bash
cargo test
cargo clippy --all-targets
cargo build --release
```

Precisa de Rust 1.89 ou mais novo, Python 3 e git, que os testes usam.

O CI repete isso no Linux e no Windows a cada push (`.github/workflows/ci.yml`). Os testes da sandbox pedem o `bubblewrap`; sem ele, são pulados.

Para lançar uma versão, muda o número no `Cargo.toml` e envia a tag `vX.Y.Z` igual. O `release.yml` testa, compila para Linux (x86_64 e ARM) e Windows e deixa um rascunho em Releases, que só aparece para os outros quando alguém publica.

`python3 bench/bench.py --label nome` mede as 11 tarefas difíceis no modelo que estiver aberto. `--check` confere só as tarefas, sem modelo. `bench/duel.py` faz a comparação com o Pi e o little-coder; com `--sensor`, espera a placa esfriar antes de cada tentativa.

## Licença

[MIT](LICENSE).
