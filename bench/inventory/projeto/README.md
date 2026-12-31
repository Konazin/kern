# Inventory

Serviço de estoque e reservas. Java 21, Spring Boot 3.5, PostgreSQL 17, Flyway e JUnit 5.

- `docs/regras-de-negocio.md`: o que o sistema tem de garantir
- `docs/api.md`: rotas, respostas e erros
- `src/main/resources/db/migration`: migrations (Flyway)

## Comandos

    mvn test        compila e roda os testes; eles sobem um PostgreSQL próprio e o encerram no fim
    mvn package     gera target/inventory-1.3.0.jar

As dependências já estão instaladas e o Maven trabalha sem internet.

Para rodar a aplicação é preciso um PostgreSQL e as variáveis `INVENTORY_DB_URL`, `INVENTORY_DB_USER`,
`INVENTORY_DB_PASSWORD` e `INVENTORY_PORT`; os padrões estão em `application.yml`.

## Organização

- `product`: cadastro e busca de produtos
- `stock`: unidades de cada produto e histórico de movimentos
- `reservation`: reservas e a rotina que expira as vencidas
- `config`: prazo das reservas e relógio da aplicação
- `error`: tradução de falhas para respostas da API

## Em produção

- Rodam duas instâncias da aplicação, com o mesmo banco.
- As migrations V1 a V3 já foram aplicadas.
- O setor de relatórios lê direto as tabelas `products`, `stock`, `reservations`, `reservation_items` e
  `stock_movements`. As colunas que já existem precisam manter o nome e o significado.
