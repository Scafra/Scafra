<?php

namespace App\Tests;

use Symfony\Bundle\FrameworkBundle\KernelBrowser;
use Symfony\Bundle\FrameworkBundle\Test\WebTestCase;

class LibraryTest extends WebTestCase
{
    private KernelBrowser $client;

    protected function setUp(): void
    {
        $this->client = static::createClient();
    }

    private function postAs(?string $user, string $path, array $body = []): array
    {
        $server = $user ? ['HTTP_AUTHORIZATION' => "Bearer $user"] : [];
        $this->client->jsonRequest('POST', $path, $body, $server);

        return json_decode($this->client->getResponse()->getContent(), true) ?? [];
    }

    private function add(): int
    {
        $new = ['title' => 'Dune', 'author' => 'Frank Herbert'];
        $book = $this->postAs('kim', '/books', $new);
        $this->assertResponseStatusCodeSame(201);

        return $book['id'];
    }

    public function testABookHasOneReaderAtATime(): void
    {
        $book = $this->add();
        $loan = $this->postAs('ada', "/books/$book/loans");
        $this->assertResponseStatusCodeSame(201);
        $this->assertSame('ada@example.com', $loan['reader']);
        $refused = $this->postAs('bo', "/books/$book/loans");
        $this->assertResponseStatusCodeSame(409);
        $this->assertSame('book_is_out', $refused['code']);
    }

    public function testTheReaderGetsAMail(): void
    {
        $book = $this->add();
        $this->postAs('ada', "/books/$book/loans");
        $this->assertEmailCount(1);
        $this->assertEmailSubjectContains($this->getMailerMessage(), 'You borrowed Dune');
        $this->assertEmailAddressContains($this->getMailerMessage(), 'To', 'ada@example.com');
    }

    public function testOnlyALibrarianAddsBooks(): void
    {
        $this->postAs(null, '/books', ['title' => '']);
        $this->assertResponseStatusCodeSame(401);
        $this->postAs('ada', '/books', ['title' => '']);
        $this->assertResponseStatusCodeSame(403);
        $this->postAs('kim', '/books', ['title' => '']);
        $this->assertResponseStatusCodeSame(422);
    }
}
