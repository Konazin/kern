package com.example.inventory.config;

import java.time.Duration;
import org.springframework.boot.context.properties.ConfigurationProperties;

@ConfigurationProperties("inventory.reservation")
public record ReservationProperties(Duration ttl, Duration expirationInterval) {
}
