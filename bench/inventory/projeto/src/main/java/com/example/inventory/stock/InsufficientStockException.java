package com.example.inventory.stock;

public class InsufficientStockException extends RuntimeException {

    public InsufficientStockException(String sku, int wanted, int available) {
        super("Product " + sku + " has " + available + " available, not " + wanted);
    }
}
