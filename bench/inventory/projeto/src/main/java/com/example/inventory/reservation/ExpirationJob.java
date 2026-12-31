package com.example.inventory.reservation;

import org.slf4j.Logger;
import org.slf4j.LoggerFactory;
import org.springframework.scheduling.annotation.Scheduled;
import org.springframework.stereotype.Component;

@Component
public class ExpirationJob {

    private static final Logger log = LoggerFactory.getLogger(ExpirationJob.class);

    private final ReservationService reservations;

    public ExpirationJob(ReservationService reservations) {
        this.reservations = reservations;
    }

    @Scheduled(fixedDelayString = "${inventory.reservation.expiration-interval}",
            initialDelayString = "${inventory.reservation.expiration-interval}")
    public void run() {
        int expired = reservations.expireOverdue();
        if (expired > 0) {
            log.info("{} reservations expired", expired);
        }
    }
}
