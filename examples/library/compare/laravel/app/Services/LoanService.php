<?php

namespace App\Services;

use App\Events\BookLent;
use App\Exceptions\BookIsOut;
use App\Models\Book;
use App\Models\Loan;
use Illuminate\Support\Facades\DB;

class LoanService
{
    public function lend(Book $book, string $reader): Loan
    {
        return DB::transaction(function () use ($book, $reader) {
            if (Loan::where('book_id', $book->id)->where('returned', false)->exists()) {
                throw new BookIsOut();
            }
            $loan = Loan::create([
                'book_id' => $book->id,
                'reader' => $reader,
                'due' => now()->addDays(config('library.loan_days')),
            ]);
            BookLent::dispatch($book, $loan);

            return $loan;
        });
    }
}
