<?php

namespace App\Events;

use App\Models\Book;
use App\Models\Loan;
use Illuminate\Foundation\Events\Dispatchable;
use Illuminate\Queue\SerializesModels;

class BookLent
{
    use Dispatchable, SerializesModels;

    public function __construct(public Book $book, public Loan $loan) {}
}
