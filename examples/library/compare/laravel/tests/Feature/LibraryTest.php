<?php

namespace Tests\Feature;

use App\Mail\LoanConfirmed;
use App\Models\Book;
use App\Models\User;
use Illuminate\Foundation\Testing\RefreshDatabase;
use Illuminate\Support\Facades\Mail;
use Tests\TestCase;

class LibraryTest extends TestCase
{
    use RefreshDatabase;

    private function user(string $email, string $role = 'reader'): User
    {
        return User::factory()->create(['email' => $email, 'role' => $role]);
    }

    private function add(): int
    {
        return $this->actingAs($this->user('kim@example.com', 'librarian'))
            ->postJson('/books', ['title' => 'Dune', 'author' => 'Frank Herbert'])
            ->assertCreated()
            ->json('id');
    }

    public function test_a_book_has_one_reader_at_a_time(): void
    {
        $book = $this->add();
        $this->actingAs($this->user('ada@example.com'))
            ->postJson("/books/{$book}/loans")
            ->assertCreated()
            ->assertJsonPath('reader', 'ada@example.com');
        $this->actingAs($this->user('bo@example.com'))
            ->postJson("/books/{$book}/loans")
            ->assertConflict()
            ->assertJsonPath('code', 'book_is_out');
    }

    public function test_the_reader_gets_a_mail(): void
    {
        Mail::fake();
        $book = $this->add();
        $this->actingAs($this->user('ada@example.com'))->postJson("/books/{$book}/loans");
        Mail::assertSent(LoanConfirmed::class, fn ($mail) => $mail->hasTo('ada@example.com')
            && $mail->hasSubject('You borrowed Dune'));
    }

    public function test_only_a_librarian_adds_books(): void
    {
        $this->postJson('/books', ['title' => ''])->assertUnauthorized();
        $this->actingAs($this->user('ada@example.com'))
            ->postJson('/books', ['title' => ''])
            ->assertForbidden();
        $this->actingAs($this->user('kim@example.com', 'librarian'))
            ->postJson('/books', ['title' => ''])
            ->assertUnprocessable();
    }
}
