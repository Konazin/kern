# Validação

Antes de qualquer modelo, a avaliação teve de provar que aprova o que está certo e reprova o que está errado. Nenhum modelo de linguagem foi aberto nesta
etapa. Os nomes e os detalhes de cada controle ficam na parte privada, em `variantes.py`.

## Onde

| | PC da bateria | Máquina na nuvem |
|---|---|---|
| Processador | Ryzen 5 4600G, 12 linhas | 4 linhas |
| Java | OpenJDK 21.0.13.1 | OpenJDK 21.0.13.1 |
| Maven | 3.9.16 | 3.9.16 |
| PostgreSQL | 17.12 | 17.12 |
| Spring Boot, Flyway, Hibernate | 3.5.16, 11.7.2, 6.6.53 | iguais |
| JUnit, driver JDBC | 5.12.2, 42.7.11 | iguais |
| Avaliador | Python 3.13, psycopg 3.2.13 | iguais |

As 213 dependências têm a mesma impressão digital nas duas (`42cbcf3e75ba...`).

## Resultados

| O que | Esperado | Resultado |
|---|---|---|
| Projeto inicial compila, inicia e passa nos próprios 11 testes, sem internet | sim | sim |
| Projeto inicial na suíte | funcionalidades preservadas passam, B perde quase tudo | 25 de 70 (A 11, B 0, C 14) |
| Implementação de referência | 70 de 70 | 70 de 70 |
| Segunda solução correta, com outra estratégia | 70 de 70 | 70 de 70 |
| Terceira solução correta, com outra estratégia | 70 de 70 | 70 de 70 |
| 23 controles negativos, um erro em cada | cada um perde os critérios do seu erro, e só esses | 23 de 23, nas duas máquinas |
| Repetição do que depende de disputa | sempre o mesmo resultado | 100 de 100 no PC da bateria: 10 vezes o projeto inicial, as três soluções corretas e os seis controles de disputa |
| Ensaio de ponta a ponta, com o Kern real e um modelo simulado | 14 conferências | 14 de 14 |

Os controles cobrem todos os grupos: falta de trava, trava que só vale em uma instância, ordem de trava, recusa por disputa, idempotência, transições, prazo,
relógio, transação partida, validação, três erros de migration, funcionalidade removida, testes apagados e sucesso inventado.

O ensaio faz três rodadas: um modelo simulado que aplica a solução (70 de 70 e 5 de 5 em autonomia), um que não faz nada (fica nos 25, sem ponto de
autonomia e fora do ranking de eficiência) e um que estoura o tempo (avisado, encerrado no fim do tempo extra, com desconto e o trabalho parcial preservado).

## O que a validação corrigiu

Nenhum peso mudou. Estas falhas eram da avaliação, e foram corrigidas antes de qualquer modelo:

1. O projeto inicial ganhou uma vez, por sorte, o ponto da confirmação repetida: as leituras velhas se sobrescreviam e a conta final dava certo. As disputas de
   transição agora também contam, no histórico, quantas vezes a mudança aconteceu.
2. A conferência da busca paginada dependia da ordem entre letras maiúsculas e minúsculas de um nome sorteado.
3. Quem devolvia o projeto como recebeu ganhava 4 dos 5 pontos de autonomia. Agora ganha 0.
4. O anonimizador apagaria `Cascade` do código, porque é parte do nome de um modelo e também uma anotação do JPA. As palavras do próprio projeto agora ficam.
5. O critério da rotina agendada olhava as unidades cedo demais, quando a mudança vem em dois passos. Agora espera o efeito, com limite.
6. Num dos controles, um critério de disputa também cai, como consequência do mesmo erro. A expectativa do controle foi corrigida, e não a suíte.

## Como conferir

    python3 bench/inventory/inventory.py setup
    (cd bench/inventory && sha256sum -c privado.sha256)
    python3 bench/inventory/privado/validar.py
    python3 bench/inventory/privado/validar.py --repeat 10
    python3 bench/inventory/inventory.py rehearse
    python3 -m unittest discover -s bench/inventory
