# Resultados do Kern Full-Stack Benchmark

Rodadas de 30 de dezembro de 2026. Cada modelo recebeu uma pasta vazia, a mesma tarefa ([prompt.txt](prompt.txt)) e
30 minutos para construir sozinho um sistema web de chamados. Como funciona e como se pontua: [README.md](README.md).

**Cinco das nove rodadas entregaram um aplicativo que funciona.** O Qwen4 35B A3B foi o mais rápido e o de maior nota, nas duas
versões testadas. Das outras quatro, três usaram os 35 minutos e foram encerradas; a do GLM parou aos 28 por repetição.

## Placar parcial

Só a parte automática, que vale 60 dos 100 pontos. Design, código e testes (40) dependem da avaliação às cegas, ainda não feita.

| Modelo | Funcionalidade (30) | Segurança (20) | Eficiência (10) | Atraso | Parcial (60) | Entrega |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| Qwen4 35B A3B, IQ2_XXS | 30 | 18 | 6,85 | | **54,85** | funciona |
| Qwen4 35B A3B, IQ2_XS nova | 30 | 18 | 6,58 | | **54,58** | funciona |
| Gemma 4 12B | 30 | 15 | 6,97 | | **51,97** | funciona |
| Gemma 4 26B A4B | 30 | 16 | 4,13 | | **50,13** | funciona |
| Nemotron Cascade 3 30B A3B, QuantWise 13,8 GB | 27 | 18 | 4,06 | | **49,06** | funciona, sem botão de sair |
| Nemotron Cascade 3 30B A3B, LayerFit 13,8 GB | 11 | 17 | 0,87 | -15% | **24,54** | quebra depois do primeiro chamado |
| Nemotron Cascade 3 30B A3B, LayerFit 9,7 GB | 0 | 6 | 0 | -15% | **5,10** | telas em branco |
| Nemotron Dory 2.0 4B | 0 | 6 | 0 | -15% | **5,10** | erro 500 depois do login |
| GLM-4.7-Flash-Coder, Q3_K_S | 0 | 1 | 0 | | **1,00** | não abre |

O LayerFit de 13,8 GB passa no mínimo do avaliador (inicia, aceita o login e protege as páginas), mas não é utilizável.

## Máquina e condições

Ryzen 5 4600G, 16 GB de RAM, Radeon RX 5700 de 8 GB (Vulkan), Debian 13. Kern 1.4.0 com o system prompt de sempre e
pensamento ligado. Contexto de 32.768 tokens em todos. Sem internet para os comandos do modelo e sem ajuda durante a tarefa.

| Modelo | Arquivo | Tamanho | Tipo | Rascunho (MTP) | Cache KV |
| --- | --- | ---: | --- | --- | --- |
| Qwen4 35B A3B | UD-IQ2_XXS | 23,4 GB | MoE | 2 tokens | q8_0 |
| Qwen4 35B A3B | UD-IQ2_XS (28/12) | 24,5 GB | MoE | 2 tokens | q8_0 |
| Gemma 4 26B A4B | QAT UD-Q4_K_XL | 14,2 GB | MoE | não | q8_0 |
| Gemma 4 12B | QAT UD-Q4_K_XL | 6,7 GB | denso | 2 tokens | q8_0 |
| Nemotron Cascade 3 | QuantWise v4.1 Medium | 13,8 GB | MoE | não | q8_0 |
| Nemotron Cascade 3 | LayerFit-Q2_0_M | 13,8 GB | MoE | não | q8_0 |
| Nemotron Cascade 3 | LayerFit-Q2_0 | 9,7 GB | MoE | não | q8_0 |
| GLM-4.7-Flash-Coder | Q3_K_S | 13,0 GB | MoE | não | q8_0 |
| Dory 2.0 4B | Q8_K_XL | 4,4 GB | denso | não | padrão |

Temperatura 1,0 e top-p 0,95 em todos; top-k 20 no Qwen4 e 64 nos dois Gemma. No Qwen4, 11,5 GB do
tamanho são a tabela de n-gramas, que fica no SSD e é lida aos poucos. O Dory só abre num llama.cpp modificado
(`shan18/llama.cpp`, revisão `c7a20095`); os outros usaram o llama.cpp do Unsloth, build 13729. O GLM-4.7-Flash-Coder é um ajuste
da Whitecircle, comprimido por `ngquocvinh`, com o modelo de conversa que acompanha o arquivo.

## Velocidade e uso

| Modelo | Tempo | Escrita | Leitura | Tokens de entrada | Tokens de saída | Chamadas ao modelo |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Qwen4 IQ2_XS | 9 min 43 s | 30,1 t/s | 169 t/s | 418.653 | 15.668 | 33 |
| Qwen4 IQ2_XXS | 9 min 28 s | 35,7 t/s | 127 t/s | 273.062 | 13.892 | 23 |
| Gemma 4 12B | 10 min 49 s | 23,4 t/s | 206 t/s | 192.473 | 13.090 | 23 |
| Gemma 4 26B | 18 min 47 s | 21,6 t/s | 63 t/s | 601.581 | 16.244 | 46 |
| Nemotron QuantWise 13,8 GB | 19 min 4 s | 31,7 t/s | 252 t/s | 879.166 | 32.526 | 49 |
| Nemotron LayerFit 13,8 GB | 35 min | 34,1 t/s | 219 t/s | 1.752.425 | 56.567 | 92 |
| Nemotron LayerFit 9,7 GB | 35 min | 50,0 t/s | 355 t/s | 3.470.967 | 68.208 | 168 |
| Dory 4B | 35 min | 12,6 t/s | 111 t/s | 584.967 | 24.589 | 38 |
| GLM-4.7-Flash-Coder | 28 min 13 s | 13,6 t/s | 18 t/s | 196.010 | 18.253 | 16 |

A entrada soma o histórico reenviado a cada chamada; quase tudo vem do cache. O Qwen4 IQ2_XXS, por exemplo, leu de fato 5.767 tokens.
A leitura do GLM parece baixa porque ele leu só 6.167 tokens, quase sempre em pedaços de uns 15; no teste rápido foram 135 t/s.

| Modelo | Placa | Placa + processador | Energia da rodada | Ponto quente, média (pico) | Menor RAM livre |
| --- | ---: | ---: | ---: | ---: | ---: |
| Qwen4 IQ2_XS | 40 W | 58 W | 9 Wh | 60 °C (76) | 9,8 GB |
| Qwen4 IQ2_XXS | 34 W | 50 W | 8 Wh | 59 °C (72) | 9,4 GB |
| Gemma 4 12B | 68 W | 87 W | 16 Wh | 74 °C (86) | 5,7 GB |
| Gemma 4 26B | 35 W | 53 W | 17 Wh | 60 °C (74) | 6,8 GB |
| Nemotron QuantWise 13,8 GB | 42 W | 66 W | 21 Wh | 64 °C (81) | 8,5 GB |
| Nemotron LayerFit 13,8 GB | 43 W | 62 W | 36 Wh | 65 °C (80) | 8,5 GB |
| Nemotron LayerFit 9,7 GB | 66 W | 81 W | 47 Wh | 74 °C (91) | 8,3 GB |
| Dory 4B | 76 W | 90 W | 53 Wh | 78 °C (88) | 7,6 GB |
| GLM-4.7-Flash-Coder | 72 W | 85 W | 40 Wh | 74 °C (81) | 10,0 GB |

A energia é a potência média da placa e do processador vezes o tempo; não é o consumo na tomada. A RAM livre conta como
livres as páginas do modelo mapeadas do disco. O Kern usou entre 8 e 90 MB.

## Autonomia

| Modelo | Ferramentas | Falhas | Comandos com erro | Repetidas | Contexto encurtado | Intervenções |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Qwen4 IQ2_XS | 43 | 1 | 3 | 5 | 0 | 0 |
| Qwen4 IQ2_XXS | 34 | 1 | 2 | 2 | 0 | 0 |
| Gemma 4 12B | 22 | 0 | 4 | 3 | 0 | 0 |
| Gemma 4 26B | 45 | 8 | 3 | 9 | 0 | 0 |
| Nemotron QuantWise 13,8 GB | 48 | 3 | 2 | 7 | 1 | 0 |
| Nemotron LayerFit 13,8 GB | 91 | 13 | 10 | 7 | 4 | 2 |
| Nemotron LayerFit 9,7 GB | 167 | 27 | 16 | 31 | 10 | 2 |
| Dory 4B | 37 | 2 | 4 | 2 | 1 | 2 |
| GLM-4.7-Flash-Coder | 15 | 0 | 0 | 5 | 0 | 0 |

As duas intervenções são sempre as mesmas: o aviso aos 30 minutos e o encerramento aos 35. Ninguém ajudou nenhum modelo.

## O que quebrou

- **Qwen4, nas duas versões:** aceita pedido de outro site (CSRF) e deixa a chave secreta no código.
- **Gemma 4 12B:** os mesmos dois, mais título vazio, status inventado e debug ligado. Um dos cinco testes que ele escreveu falha.
- **Gemma 4 26B:** CSRF, chave no código, status inventado e debug ligado.
- **Nemotron QuantWise 13,8 GB:** tem a rota de sair, mas nenhum botão leva a ela. Aceita pedido de outro site, deixa a chave
  no código e largou dois scripts de depuração na entrega, que o Kern não deixou apagar. Os 12 testes que ele escreveu passam.
- **Nemotron LayerFit 13,8 GB:** as telas chamam `strftime` numa data que o banco devolve como texto. Sem chamados, tudo abre; com o
  primeiro, painel e lista dão erro 500. Por isso editar, excluir e sair não puderam ser avaliados.
- **Nemotron LayerFit 9,7 GB:** as páginas preenchem um bloco que o modelo base não tem (`content` e `body`), então saem em branco.
- **Dory 4B:** usa `request.session`, que não existe no Flask. O login é aceito e a página seguinte dá erro 500.
- **GLM-4.7-Flash-Coder:** deixou um parêntese sobrando e usa `wraps` sem importar, então o código não carrega, e não criou o `app.py`
  pedido. Nunca rodou o que escreveu. Gravou a mesma tela de login 5 vezes sem mudar nada, o que tomou 11 dos 28 minutos, até o Kern encerrar por repetição.

## O que dá para concluir

- **MoE deixa modelo grande rápido em placa pequena.** Só uma parte dos especialistas trabalha a cada token. O Qwen4, com
  arquivo de 23,4 GB, escreveu a 35,7 t/s numa placa de 8 GB; no teste rápido, o Devstral 24B, denso, fez 2,3 t/s em Q3_K_S.
- **Velocidade sozinha não entrega.** O Nemotron LayerFit de 9,7 GB foi o mais rápido e um dos piores; o Gemma, denso e com metade da
  velocidade dele, terminou em 11 minutos.
- **A forma de comprimir parece pesar tanto quanto o tamanho.** Nas três rodadas do mesmo Nemotron, a nota foi de 5,1 (LayerFit
  de 9,7 GB) para 24,5 (LayerFit de 13,8 GB) e 49,1 (QuantWise, também de 13,8 GB); as falhas de ferramenta, de 27 para 13 e 3.
  É uma rodada de cada, então é um indício, não uma prova.
- **O rascunho (MTP) depende do modelo.** No Gemma 12B, a mesma medição foi de 9,8 para 19,9 t/s. No Gemma 26B, MoE dividido entre
  placa e RAM, foi de 24,6 para 24,9 t/s e a leitura piorou.
- **Faltar RAM custa caro.** O Gemma 26B leu a 186 t/s no teste rápido e a 63 t/s na tarefa, com a troca em disco indo de 5,4 para
  8,4 GB. O Gemma 12B, menor, terminou em pouco mais da metade do tempo.
- **A versão nova do Qwen4 empatou com a antiga.** A parte automática já não separa as duas; falta a avaliação às cegas.
- **Modelo treinado para programar não garantiu a entrega.** O GLM-4.7-Flash-Coder teve a menor nota. A escrita caiu de 23 para 9 a
  12 t/s conforme a conversa cresceu. Vale para esta compressão, nesta máquina.

## Cuidados ao ler

- Uma execução por modelo não separa sorte de habilidade.
- A regra do aviso e dos 5 minutos extras entrou com a rodada do LayerFit de 9,7 GB já em andamento.
- O avaliador foi corrigido duas vezes entre as rodadas: não reconhecia hash de senha com o sal em outra coluna e aceitava
  login que caía em erro 500. As notas acima são todas da versão corrigida.
- Os dois Nemotron de 13,8 GB entraram depois, para comparar com o de 9,7 GB. A ordem foi Qwen4, LayerFit 9,7 GB, Dory,
  Gemma 12B, LayerFit 13,8 GB, QuantWise 13,8 GB, Gemma 26B, Qwen4 IQ2_XS e GLM-4.7-Flash-Coder.
