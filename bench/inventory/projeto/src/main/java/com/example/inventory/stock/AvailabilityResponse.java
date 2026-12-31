package com.example.inventory.stock;

import com.example.inventory.product.Product;

public record AvailabilityResponse(String sku, int onHand, int reserved, int available) {

    static AvailabilityResponse of(Product product, Stock stock) {
        return new AvailabilityResponse(product.getSku(), stock.getOnHand(), stock.getReserved(), stock.getAvailable());
    }
}
