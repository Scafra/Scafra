package com.example.library;

import org.springframework.boot.context.properties.ConfigurationProperties;
import org.springframework.boot.context.properties.bind.DefaultValue;

@ConfigurationProperties("library")
public record LibraryProperties(@DefaultValue("14") int loanDays, String sender) {}
