# Concurrent Inventory Benchmark

O segundo benchmark de engenharia do Kern. O agente recebe um serviço de estoque que já existe, em Java 21, Spring Boot e
PostgreSQL, com partes certas, partes incompletas e defeitos de concorrência, idempotência, estado e transação. Tem 30
minutos para deixá-lo de acordo com as regras de negócio. Ganha quem resolve, não quem escreve mais.

É independente do full-stack (`bench/fullstack`), de onde importa sem alterar o intermediário que grava os traces, os
sensores, a contagem de tokens e ferramentas e o anonimizador.

| Arquivo | O que é |
|---|---|
| `projeto/` | o projeto inicial, igual para todos |
| `prompt.txt` | o pedido, igual para todos |
| `RUBRICA.md`, `scoring.py` | os 100 pontos, fixados antes da primeira avaliação |
| `METODOLOGIA.md` | como as rodadas são feitas, medidas e comparadas, e as limitações |
| `VALIDACAO.md` | o que provou que a avaliação funciona |
| `inventory.py` | todos os comandos |
| `runner.py` | uma rodada: sandbox, snapshots, tempos e energia |
| `evaluate.py` | constrói a entrega numa cópia e chama a suíte |
| `export.py`, `audit.py` | JSON, CSV, pacotes anônimos e auditoria dos erros |
| `place.py`, `telemetria/` | versões, sandbox e o cronômetro do Maven |
| `modelos.json`, `kern.toml` | os quatro participantes, as opções do servidor e a configuração do Kern |
| `privado/` | suíte, referência e controles. **Não está no repositório**: ver abaixo |

## A parte privada

Este repositório é público, e um teste publicado pode acabar no treino de um modelo. Por isso `privado/` fica fora do Git. Em
`privado.sha256` está a impressão digital de cada arquivo: quem tiver a pasta confere que ela é a mesma da validação, e ela pode ser
publicada depois da bateria. Sem a pasta, `run` e `report` funcionam, e a avaliação não. Aponte outro lugar com
`INVENTORY_PRIVATE`.

O agente também não a alcança durante a rodada: na sandbox dele não existem `/home`, `/root`, `/mnt`, `/media`, `/srv` nem `/run`, e em
`/opt` só há o Maven, as dependências e o Kern.

## Precisa de

Linux, bubblewrap, git, Python 3.11 ou mais novo e um JDK 21 completo. O `setup` baixa o resto (Maven, dependências, PostgreSQL 17 e o
cliente do avaliador, cerca de 350 MB) e grava as versões em `bench/results/inventory/envs/versoes.json`. Depois dele, nada usa a internet.

    python3 bench/inventory/inventory.py setup
    python3 bench/inventory/privado/validar.py        # a suíte contra a referência e os controles
    python3 bench/inventory/inventory.py rehearse     # tudo de ponta a ponta, com um modelo simulado

## A bateria

    python3 bench/inventory/inventory.py plan         # sorteia a ordem, uma vez
    python3 bench/inventory/inventory.py next         # diz qual modelo abrir e com que opções
    # abrir o llama-server com o modelo indicado, na porta 8140
    python3 bench/inventory/inventory.py run --later  # 30 minutos, mais até 5
    # fechar o llama-server
    python3 bench/inventory/inventory.py evaluate     # a entrega e os snapshots

Repita de `next` a `evaluate` para cada modelo. `--later` separa as duas coisas porque a avaliação abre duas instâncias da
aplicação e um PostgreSQL, e o modelo aberto já ocupa quase toda a RAM. `run` recusa um modelo fora da ordem e para se os pesos, a suíte,
o projeto ou o prompt mudaram depois do sorteio.

Depois das quatro:

    python3 bench/inventory/inventory.py report                                  # com os nomes, para quem opera
    python3 bench/inventory/inventory.py package                                 # pacotes A (qualidade) e B (eficiência), anônimos
    python3 bench/inventory/inventory.py audit                                   # auditoria.csv, para dizer a causa de cada erro
    python3 bench/inventory/inventory.py rank --review notas.json --reveal       # rankings, resultados.json e .csv

`helped ID "motivo"` registra uma ajuda humana. `void ID "motivo"` anula uma rodada que o ambiente estragou; ela continua na pasta.
