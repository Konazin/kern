# Metodologia

## O que é comparado

Quatro modelos, uma repetição cada, com o mesmo Kern, o mesmo prompt, o mesmo projeto e a mesma configuração (`kern.toml`, com pensamento
ligado). As opções do servidor seguem o que já funcionou para cada modelo neste PC e ficam em `modelos.json`. Com uma repetição, uma diferença pequena
entre dois modelos não prova nada: a leitura honesta é por grupos de critérios, não por décimos.

## Uma rodada

1. A ordem é sorteada uma vez, por `plan`, antes da primeira. A semente e as impressões digitais da rubrica, da suíte, do projeto e do prompt ficam no
   plano privado, e `run` para se alguma mudar. Na `bateria-2` o Qwen4 abriu por escolha de quem conduz, feita antes de haver resultado (`plan --first`), e só
   os outros três foram sorteados.
2. O agente recebe uma cópia do projeto inicial com um commit. A impressão digital dessa cópia é gravada em cada rodada.
3. Ele trabalha numa sandbox só com o projeto e as ferramentas. Os comandos dele rodam sem internet, na sandbox do próprio Kern.
4. O banco é independente por rodada, e por execução: os testes do projeto sobem um PostgreSQL próprio numa pasta temporária da rodada.
5. Aos 30 minutos o modelo é avisado. Tem até 5 minutos extras, com 3% a menos por minuto, e depois a execução é encerrada.
6. O calor (ponto quente a 90 °C por 5 s) ou a falta de RAM (menos de 600 MB por 10 s) encerram a rodada, com o motivo escrito.

## Snapshots

Aos 5, 10, 20 e 30 minutos, e no fim, uma linha de baixa prioridade fora da sandbox copia os arquivos do projeto, sem `target` nem `.git`. O agente não
para, não recebe mensagem e nada roda na pasta dele. A cópia leva milésimos de segundo.

Se um arquivo muda durante a cópia, ela é refeita até três vezes; se continuar mudando, o snapshot é marcado `inconsistent`. Se a rodada já acabou, é
`not_reached`. Nenhum dos dois recebe nota. Cada snapshot também diz se o modelo estava escrevendo naquele instante. Um snapshot que não compila é avaliado
como está: o projeto estava quebrado naquele minuto, e isso é um resultado.

A suíte só avalia snapshots depois da rodada, em cópias, com o modelo fechado.

## A avaliação

`evaluate.py` constrói a entrega numa cópia e roda, em sandboxes sem internet:

- **critérios de API, concorrência e reinício**: duas instâncias do jar no mesmo PostgreSQL 17, com os pedidos alternados entre elas;
- **migration**: uma instância sobre um banco de produção de mentira, com 30 produtos, 150 reservas e chaves repetidas;
- **testes originais do projeto**, na versão original, contra o código entregue;
- **testes do agente**, no código dele e no código inicial, como material para a nota E.

Nas disputas, a suíte trava no banco as linhas disputadas, solta os pedidos juntos, pergunta ao PostgreSQL quem está esperando e só então
libera. Isso arma a disputa sempre, sem depender de esperas fixas. Metade das repetições usa só a largada junta, para não favorecer quem usa
travas no banco. A suíte confere efeitos (respostas e linhas), e aceita qualquer estratégia que os garanta.

O tempo é do relógio da aplicação, que o projeto já deixa ajustar no ambiente de testes. Nenhum teste espera 15 minutos.

O que falha por culpa da própria suíte vira `not_evaluated`, nunca erro do modelo.

## O que o agente pode fazer

`--commands auto` do Kern aprova comandos que só leem o projeto e os testes. Como não há ninguém para aprovar o resto, `runner.py` libera também os
comandos do Maven que compilam e testam, escritos um a um. O Kern compara o comando inteiro, então `mvn test -Dtest=UmaClasse` é recusado: ver
as limitações.

## Medidas

As do full-stack, com os mesmos nomes, mais:

- `times.inference_s`: leitura e escrita, segundo o llama-server;
- `times.compile_s`, `times.tests_s`, `times.other_build_s`: cada etapa do Maven, por uma extensão instalada no Maven do benchmark que não escreve na tela;
- `times.tools_wait_s`: do fim de uma resposta ao pedido seguinte. Contém os três anteriores, o início do Maven e o próprio Kern;
- `energy_wh`: placa e processador, somados segundo a segundo;
- `diff`: linhas contra o projeto inicial. Descreve, não pontua;
- `tools.initial_files_rewritten`: arquivos do projeto reescritos inteiros.

`machine.agent_ram_peak_mb` é o Kern com o Maven, os testes e o PostgreSQL deles, não só o Kern. O que o PC não mede fica `N/A`, nunca zero.

## Qualidade e eficiência

São dois rankings, descritos na `RUBRICA.md`. A tabela conjunta os põe lado a lado e marca a fronteira; nenhum número soma os dois.

## Às cegas

Cada rodada tem um código sorteado. O pacote A não diz modelo, ordem, duração nem gasto, e é avaliado antes de o pacote B ser aberto. O empacotador procura
os nomes de novo no pacote pronto e o apaga se achar algum. O estilo do código ainda pode sugerir um modelo a quem o conhece bem: peça para anotar.

## Auditoria dos erros

Os traces guardam cada pedido e cada resposta, inteiros. `audit` lista os eventos (ferramenta que falhou, comando recusado, repetição, resposta cortada, fim
forçado, critério perdido) com o arquivo que prova cada um, e deixa a causa em branco. Uma pessoa escolhe entre `modelo`, `harness`, `engine`,
`ambiente`, `interacao` e `inconclusiva`. Nada é atribuído sozinho.

## O piloto

A `bateria-1` teve uma rodada só, do Qwen4, e ficou guardada como piloto, fora das comparações. O Kern a encerrou aos 11 minutos: por padrão ele para depois de 40
passos seguidos sem mudar arquivo, e o modelo tinha lido o projeto duas vezes, porque um pensamento que bateu no teto de 8.192 tokens fez o Kern
descartar as leituras. A entrega era o projeto inicial, com 25 de 70.

Quem conduz decidiu, depois de ver isso, desligar o limite de passos (`step_limit = false` em `kern.toml`) para os quatro, e recomeçar na `bateria-2`. Projeto,
prompt, suíte e pesos são os mesmos. O Qwen4 é o único com uma segunda chance, e isso precisa acompanhar o resultado dele.

## Limitações

- **Uma repetição por modelo.** Não há medida de variação.
- **Comandos do Maven com argumentos livres são recusados pelo Kern** (`-Dtest=...`, `-pl`, `spring-boot:run`). É atrito do harness, igual para todos, e aparece na auditoria como comando recusado.
- **O agente não consegue deixar a aplicação aberta e fazer pedidos a ela**: cada comando do Kern tem a própria rede e 120 segundos. Ele verifica por testes.
- **A RAM é disputada.** Maven, testes e PostgreSQL somam até cerca de 1 GB por alguns segundos, com o modelo aberto. Num modelo grande isso pode
  ir para o swap e deixar a leitura mais lenta, e pesa mais em quem testa mais.
- **O tempo de compilação depende do PC**, então os tempos só se comparam no mesmo computador.
- **Alguns critérios caem juntos.** Quem não trava o estoque perde vários pontos de B pelo mesmo motivo. Os controles documentam quais.
- **D e E são opinião com critérios.** Uma pessoa só não mede concordância.
- **A suíte lê as tabelas que o README do projeto declara como contrato.** Uma solução que as troque perde pontos, mesmo que a API funcione.
- **O texto do projeto é em português e o código em inglês**, como no uso real do Kern por aqui. Um modelo pior em português sai prejudicado.
- **A checagem de Python do Kern não atua aqui**: o projeto é em Java.
