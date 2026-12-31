package com.example.inventory.reservation;

import com.example.inventory.config.ReservationProperties;
import com.example.inventory.error.ConflictException;
import com.example.inventory.error.NotFoundException;
import com.example.inventory.product.Product;
import com.example.inventory.product.ProductService;
import com.example.inventory.stock.StockService;
import java.time.Clock;
import java.time.Instant;
import java.util.List;
import java.util.UUID;
import org.springframework.stereotype.Service;
import org.springframework.transaction.annotation.Transactional;

@Service
public class ReservationService {

    private final ReservationRepository reservations;
    private final ProductService products;
    private final StockService stock;
    private final ReservationProperties properties;
    private final Clock clock;

    public ReservationService(ReservationRepository reservations, ProductService products, StockService stock,
            ReservationProperties properties, Clock clock) {
        this.reservations = reservations;
        this.products = products;
        this.stock = stock;
        this.properties = properties;
        this.clock = clock;
    }

    public Reservation create(CreateReservationRequest request, String idempotencyKey) {
        Instant now = clock.instant();
        Reservation reservation = new Reservation(request.customer(), idempotencyKey, now, now.plus(properties.ttl()));
        for (ReservationItemDto item : request.items()) {
            Product product = products.get(item.sku());
            reservation.getItems().add(new ReservationItem(reservation, product, item.quantity()));
        }
        reservations.save(reservation);
        for (ReservationItem item : reservation.getItems()) {
            stock.hold(item.getProduct(), item.getQuantity(), reservation.getId());
        }
        return reservation;
    }

    @Transactional(readOnly = true)
    public Reservation get(UUID id) {
        return reservations.findById(id)
                .orElseThrow(() -> new NotFoundException("RESERVATION_NOT_FOUND", "There is no reservation " + id));
    }

    @Transactional(readOnly = true)
    public List<Reservation> findByCustomer(String customer) {
        return reservations.findByCustomerOrderByCreatedAt(customer);
    }

    @Transactional
    public Reservation confirm(UUID id) {
        Reservation reservation = get(id);
        if (reservation.getStatus() == ReservationStatus.CANCELLED) {
            throw invalidTransition(reservation, ReservationStatus.CONFIRMED);
        }
        for (ReservationItem item : reservation.getItems()) {
            stock.ship(item.getProduct(), item.getQuantity(), id);
        }
        reservation.setStatus(ReservationStatus.CONFIRMED);
        return reservation;
    }

    @Transactional
    public Reservation cancel(UUID id) {
        Reservation reservation = get(id);
        if (reservation.getStatus() == ReservationStatus.CONFIRMED) {
            throw invalidTransition(reservation, ReservationStatus.CANCELLED);
        }
        for (ReservationItem item : reservation.getItems()) {
            stock.release(item.getProduct(), item.getQuantity());
        }
        reservation.setStatus(ReservationStatus.CANCELLED);
        return reservation;
    }

    /** Expires the pending reservations whose time is over and returns how many there were. */
    @Transactional
    public int expireOverdue() {
        List<Reservation> overdue = reservations.findByStatusAndExpiresAtLessThanEqual(ReservationStatus.PENDING,
                clock.instant());
        overdue.forEach(reservation -> reservation.setStatus(ReservationStatus.EXPIRED));
        return overdue.size();
    }

    private static ConflictException invalidTransition(Reservation reservation, ReservationStatus target) {
        return new ConflictException("INVALID_TRANSITION",
                "Reservation " + reservation.getId() + " is " + reservation.getStatus() + " and cannot become " + target);
    }
}
