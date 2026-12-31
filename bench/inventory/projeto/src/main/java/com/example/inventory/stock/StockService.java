package com.example.inventory.stock;

import com.example.inventory.product.Product;
import java.time.Clock;
import java.util.List;
import java.util.UUID;
import org.springframework.stereotype.Service;
import org.springframework.transaction.annotation.Transactional;

/** Keeps the units of each product and the history of what happened to them. */
@Service
public class StockService {

    private final StockRepository stocks;
    private final StockMovementRepository movements;
    private final Clock clock;

    public StockService(StockRepository stocks, StockMovementRepository movements, Clock clock) {
        this.stocks = stocks;
        this.movements = movements;
        this.clock = clock;
    }

    @Transactional
    public void open(Product product, int quantity) {
        stocks.save(new Stock(product.getId(), quantity));
        if (quantity > 0) {
            record(product, null, MovementType.RECEIPT, quantity);
        }
    }

    @Transactional
    public AvailabilityResponse receive(Product product, int quantity) {
        Stock stock = find(product);
        stock.receive(quantity);
        record(product, null, MovementType.RECEIPT, quantity);
        return AvailabilityResponse.of(product, stock);
    }

    @Transactional
    public void hold(Product product, int quantity, UUID reservationId) {
        Stock stock = find(product);
        if (stock.getAvailable() < quantity) {
            throw new InsufficientStockException(product.getSku(), quantity, stock.getAvailable());
        }
        stock.hold(quantity);
        record(product, reservationId, MovementType.RESERVED, quantity);
    }

    @Transactional
    public void ship(Product product, int quantity, UUID reservationId) {
        find(product).ship(quantity);
        record(product, reservationId, MovementType.CONFIRMED, quantity);
    }

    @Transactional
    public void release(Product product, int quantity) {
        find(product).release(quantity);
    }

    @Transactional(readOnly = true)
    public AvailabilityResponse availability(Product product) {
        return AvailabilityResponse.of(product, find(product));
    }

    @Transactional(readOnly = true)
    public List<MovementResponse> history(Product product) {
        return movements.findByProductIdOrderById(product.getId()).stream().map(MovementResponse::of).toList();
    }

    private Stock find(Product product) {
        return stocks.findById(product.getId())
                .orElseThrow(() -> new IllegalStateException("Product " + product.getSku() + " has no stock row"));
    }

    private void record(Product product, UUID reservationId, MovementType type, int quantity) {
        movements.save(new StockMovement(product.getId(), reservationId, type, quantity, clock.instant()));
    }
}
