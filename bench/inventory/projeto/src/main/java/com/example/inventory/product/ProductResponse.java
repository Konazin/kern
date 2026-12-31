package com.example.inventory.product;

import java.time.Instant;

public record ProductResponse(String sku, String name, Instant createdAt) {

    static ProductResponse of(Product product) {
        return new ProductResponse(product.getSku(), product.getName(), product.getCreatedAt());
    }
}
