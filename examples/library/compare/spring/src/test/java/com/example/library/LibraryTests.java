package com.example.library;

import static org.assertj.core.api.Assertions.assertThat;
import static org.mockito.ArgumentMatchers.any;
import static org.mockito.Mockito.timeout;
import static org.mockito.Mockito.verify;
import static org.springframework.security.test.web.servlet.request.SecurityMockMvcRequestPostProcessors.user;
import static org.springframework.test.web.servlet.request.MockMvcRequestBuilders.post;
import static org.springframework.test.web.servlet.result.MockMvcResultMatchers.jsonPath;
import static org.springframework.test.web.servlet.result.MockMvcResultMatchers.status;

import com.jayway.jsonpath.JsonPath;
import org.junit.jupiter.api.Test;
import org.mockito.ArgumentCaptor;
import org.springframework.beans.factory.annotation.Autowired;
import org.springframework.boot.test.context.SpringBootTest;
import org.springframework.boot.webmvc.test.autoconfigure.AutoConfigureMockMvc;
import org.springframework.http.MediaType;
import org.springframework.mail.SimpleMailMessage;
import org.springframework.mail.javamail.JavaMailSenderImpl;
import org.springframework.test.context.bean.override.mockito.MockitoBean;
import org.springframework.test.web.servlet.MockMvc;

@SpringBootTest
@AutoConfigureMockMvc
class LibraryTests {

    @Autowired
    MockMvc http;

    @MockitoBean
    JavaMailSenderImpl mailer;

    int add() throws Exception {
        var answer = http.perform(post("/books")
                        .with(user("kim@example.com").roles("librarian"))
                        .contentType(MediaType.APPLICATION_JSON)
                        .content("{\"title\": \"Dune\", \"author\": \"Frank Herbert\"}"))
                .andExpect(status().isCreated())
                .andReturn();
        return JsonPath.read(answer.getResponse().getContentAsString(), "$.id");
    }

    @Test
    void aBookHasOneReaderAtATime() throws Exception {
        int book = add();
        http.perform(post("/books/{id}/loans", book).with(user("ada@example.com")))
                .andExpect(status().isCreated())
                .andExpect(jsonPath("$.reader").value("ada@example.com"));
        http.perform(post("/books/{id}/loans", book).with(user("bo@example.com")))
                .andExpect(status().isConflict())
                .andExpect(jsonPath("$.code").value("book_is_out"));
    }

    @Test
    void theReaderGetsAMail() throws Exception {
        http.perform(post("/books/{id}/loans", add()).with(user("ada@example.com")));
        var mail = ArgumentCaptor.forClass(SimpleMailMessage.class);
        verify(mailer, timeout(5000)).send(mail.capture());
        assertThat(mail.getValue().getTo()).containsExactly("ada@example.com");
        assertThat(mail.getValue().getSubject()).isEqualTo("You borrowed Dune");
    }

    @Test
    void onlyALibrarianAddsBooks() throws Exception {
        var empty = post("/books").contentType(MediaType.APPLICATION_JSON).content("{\"title\": \"\"}");
        http.perform(empty).andExpect(status().isUnauthorized());
        http.perform(empty.with(user("ada@example.com"))).andExpect(status().isForbidden());
        http.perform(empty.with(user("kim@example.com").roles("librarian")))
                .andExpect(status().isBadRequest());
    }
}
