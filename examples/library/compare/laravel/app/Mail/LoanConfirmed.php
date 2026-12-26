<?php

namespace App\Mail;

use App\Models\Book;
use App\Models\Loan;
use Illuminate\Mail\Mailable;
use Illuminate\Mail\Mailables\Content;
use Illuminate\Mail\Mailables\Envelope;

class LoanConfirmed extends Mailable
{
    public function __construct(public Book $book, public Loan $loan) {}

    public function envelope(): Envelope
    {
        return new Envelope(subject: "You borrowed {$this->book->title}");
    }

    public function content(): Content
    {
        return new Content(htmlString: "Bring it back before {$this->loan->due->toDateString()}.");
    }
}
