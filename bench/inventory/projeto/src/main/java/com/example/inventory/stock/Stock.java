package com.example.inventory.stock;

import jakarta.persistence.Column;
import jakarta.persistence.Entity;
import jakarta.persistence.Id;
import jakarta.persistence.Table;

@Entity
@Table(name = "stock")
public class Stock {

    @Id
    @Column(name = "product_id")
    private Long productId;

    @Column(name = "on_hand", nullable = false)
    private int onHand;

    @Column(nullable = false)
    private int reserved;

    protected Stock() {
    }

    public Stock(Long productId, int onHand) {
        this.productId = productId;
        this.onHand = onHand;
    }

    public void receive(int quantity) {
        onHand += quantity;
    }

    public void hold(int quantity) {
        reserved += quantity;
    }

    public void release(int quantity) {
        reserved -= quantity;
    }

    public void ship(int quantity) {
        reserved -= quantity;
        onHand -= quantity;
    }

    public Long getProductId() {
        return productId;
    }

    public int getOnHand() {
        return onHand;
    }

    public int getReserved() {
        return reserved;
    }

    public int getAvailable() {
        return onHand - reserved;
    }
}
